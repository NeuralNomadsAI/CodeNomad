use super::*;
use crate::{App, Workspace, auth, files, opencode, settings};
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
    routing::any,
};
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

fn make_dir_link(link: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let out = std::process::Command::new("cmd")
            .creation_flags(0x0800_0000)
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink /J failed: {}", String::from_utf8_lossy(&out.stderr));
    }
}

fn remove_dir_link(link: &Path) {
    #[cfg(unix)]
    let _ = std::fs::remove_file(link);
    #[cfg(windows)]
    let _ = std::fs::remove_dir(link);
}

fn make_app(data_dir: &Path, root_dir: &Path, unrestricted: bool, native: opencode::Native) -> Shared {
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
        unrestricted,
        settings,
        Value::Null,
        native,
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
async fn settle_files_cleanup_clone_refuses_put_until_the_swap_finishes() {
    check_clone_put("repo", "keep.txt", "other.txt").await;
}

#[cfg(unix)]
#[tokio::test]
async fn exact_files_cleanup_clone_protects_the_spaced_name_only() {
    check_clone_put("repo /", "repo /keep.txt", "repo/keep.txt").await;
}

async fn check_clone_put(destination: &str, file: &str, sibling_path: &str) {
    use tokio::io::AsyncWriteExt;

    let _git = crate::git::test_git_serial().await;
    let root = crate::shared::test_dir("files-clone-put");
    let _cleanup = CleanupDir(root.clone());
    let dest = root.join(destination);
    std::fs::create_dir(&dest).unwrap();
    std::fs::create_dir_all(root.join(sibling_path).parent().unwrap()).unwrap();
    let app = make_app(&root, &root, false, opencode::Native::test_connection(([127, 0, 0, 1], 9).into()));
    let parent = add_workspace(&app, &root);
    let id = if file.contains('/') { parent } else { add_workspace(&app, &dest) };
    let (base, server) = spawn_router(app.clone()).await;
    let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(5)).build().unwrap();
    let put = |id: Uuid, path: &str| {
        client
            .put(format!("{base}/api/workspaces/{id}/files/content"))
            .query(&[("path", path)])
            .json(&json!({"contents":"keep"}))
            .send()
    };
    let (mut peer, clone) = crate::workspace_clone::tests::paused_clone(app, &dest, true).await;
    let during = put(id, file).await;
    let sibling = put(parent, sibling_path).await;
    peer.write_all(b"0000").await.unwrap();
    peer.shutdown().await.unwrap();
    let (status, response) = tokio::time::timeout(Duration::from_secs(10), clone).await.unwrap().unwrap();
    assert_eq!(status, Status::CREATED, "{response}");
    assert!(dest.join(".git").is_dir());
    let path = dest.join("keep.txt");
    assert_eq!(during.unwrap().status(), Status::CONFLICT, "after cleanup: {:?}", std::fs::read_to_string(&path));
    assert_eq!(sibling.unwrap().status(), Status::NO_CONTENT);
    assert_eq!(std::fs::read_to_string(root.join(sibling_path)).unwrap(), "keep");
    assert_eq!(put(id, file).await.unwrap().status(), Status::NO_CONTENT);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "keep");
    server.abort();
}

#[tokio::test]
async fn exact_files_folder_creation_cannot_disappear_in_a_cleanup_clone() {
    use tokio::io::AsyncWriteExt;

    let _git = crate::git::test_git_serial().await;
    let root = crate::shared::test_dir("files-clone-folder");
    let _cleanup = CleanupDir(root.clone());
    let dest = root.join("repo");
    std::fs::create_dir(&dest).unwrap();
    make_dir_link(&root.join("linked"), &dest);
    let app = make_app(&root, &root, false, opencode::Native::test_connection(([127, 0, 0, 1], 9).into()));
    let (base, server) = spawn_router(app.clone()).await;
    let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(5)).build().unwrap();
    let mkdir = |parent: &str| {
        client.post(format!("{base}/api/filesystem/folders")).json(&json!({"parentPath":parent,"name":"keep"})).send()
    };
    let (mut peer, clone) = crate::workspace_clone::tests::paused_clone(app, &dest, true).await;
    let during = mkdir("repo").await;
    let linked = mkdir("linked").await;
    let sibling = mkdir(".").await;
    peer.write_all(b"0000").await.unwrap();
    peer.shutdown().await.unwrap();
    let (status, response) = tokio::time::timeout(Duration::from_secs(10), clone).await.unwrap().unwrap();
    assert_eq!(status, Status::CREATED, "{response}");
    assert_eq!(during.unwrap().status(), Status::CONFLICT, "folder retained: {}", dest.join("keep").exists());
    assert_eq!(linked.unwrap().status(), Status::CONFLICT);
    assert_eq!(sibling.unwrap().status(), Status::CREATED);
    assert!(root.join("keep").is_dir());
    assert_eq!(mkdir("repo").await.unwrap().status(), Status::CREATED);
    assert!(dest.join("keep").is_dir());
    server.abort();
}

#[tokio::test]
async fn delta_files_direct_clone_cannot_lose_an_acknowledged_folder_when_git_fails() {
    let _git = crate::git::test_git_serial().await;
    let root = crate::shared::test_dir("files-direct-clone-folder");
    let _cleanup = CleanupDir(root.clone());
    let dest = root.join("repo");
    let app = make_app(&root, &root, false, opencode::Native::test_connection(([127, 0, 0, 1], 9).into()));
    let (base, server) = spawn_router(app.clone()).await;
    let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(5)).build().unwrap();
    let mkdir = |parent: &str| {
        client.post(format!("{base}/api/filesystem/folders")).json(&json!({"parentPath":parent,"name":"keep"})).send()
    };
    assert!(!dest.exists());
    let (peer, clone) = crate::workspace_clone::tests::paused_clone(app, &dest, false).await;
    assert!(dest.is_dir());
    let during = mkdir("repo").await;
    let sibling = mkdir(".").await;
    // EOF before the ref advertisement makes Git clean up its newly created destination.
    drop(peer);
    let (status, response) = tokio::time::timeout(Duration::from_secs(10), clone).await.unwrap().unwrap();
    assert_eq!(status, Status::CONFLICT, "{response}");
    assert_eq!(during.unwrap().status(), Status::CONFLICT, "folder retained: {}", dest.join("keep").exists());
    assert_eq!(sibling.unwrap().status(), Status::CREATED);
    assert!(root.join("keep").is_dir());
    std::fs::create_dir_all(&dest).unwrap();
    assert_eq!(mkdir("repo").await.unwrap().status(), Status::CREATED);
    server.abort();
}

#[tokio::test]
async fn file_search_sees_a_confirmed_creation_on_the_next_identical_query() {
    let root = crate::shared::test_dir("files-search-create");
    let _cleanup = CleanupDir(root.clone());
    let app = make_app(&root, &root, false, opencode::Native::test_connection(([127, 0, 0, 1], 9).into()));
    let id = add_workspace(&app, &root);
    let (base, server) = spawn_router(app).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let files = format!("{base}/api/workspaces/{id}/files");
    let search = format!("{files}/search?q=needle");
    assert_eq!(client.get(&search).send().await.unwrap().json::<Value>().await.unwrap(), json!([]));
    let put = client.put(format!("{files}/content?path=needle.txt")).json(&json!({"contents":"new"}));
    assert_eq!(put.send().await.unwrap().status(), Status::NO_CONTENT);
    let next = client.get(&search).send().await.unwrap().json::<Value>().await.unwrap();
    let fresh = client.get(format!("{search}&refresh=true")).send().await.unwrap().json::<Value>().await.unwrap();
    server.abort();
    assert_eq!(fresh[0]["path"], "needle.txt");
    assert_eq!(next, fresh);
}

#[tokio::test]
async fn review_files_search_sees_creation_from_the_linked_workspace() {
    search_after_link_target_creation("linked/needle.txt", |a, b| make_dir_link(&a.join("linked"), b)).await;
}

#[cfg(unix)]
#[tokio::test]
async fn settle_files_search_sees_a_dangling_link_after_its_target_is_created() {
    search_after_link_target_creation("needle.txt", |a, _| {
        std::os::unix::fs::symlink("../b/needle.txt", a.join("needle.txt")).unwrap();
    })
    .await;
}

async fn search_after_link_target_creation(expected: &str, link: impl FnOnce(&Path, &Path)) {
    let root = crate::shared::test_dir("files-search-linked");
    let _cleanup = CleanupDir(root.clone());
    let (a, b) = (root.join("a"), root.join("b"));
    std::fs::create_dir(&a).unwrap();
    std::fs::create_dir(&b).unwrap();
    link(&a, &b);
    let app = make_app(&root, &root, false, opencode::Native::test_connection(([127, 0, 0, 1], 9).into()));
    let (reader, writer) = (add_workspace(&app, &a), add_workspace(&app, &b));
    let (base, server) = spawn_router(app).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let search = format!("{base}/api/workspaces/{reader}/files/search?q=needle");
    let save = format!("{base}/api/workspaces/{writer}/files/content?path=needle.txt");
    assert_eq!(client.get(&search).send().await.unwrap().json::<Value>().await.unwrap(), json!([]));
    let put = client.put(save).json(&json!({"contents":"new"})).send().await.unwrap();
    assert_eq!(put.status(), Status::NO_CONTENT);
    let next = client.get(&search).send().await.unwrap().json::<Value>().await.unwrap();
    let fresh = client.get(format!("{search}&refresh=true")).send().await.unwrap().json::<Value>().await.unwrap();
    server.abort();
    assert_eq!(fresh[0]["path"], expected);
    assert_eq!(next, fresh);
}

#[cfg(unix)]
#[tokio::test]
async fn file_search_does_not_alias_a_literal_backslash_to_a_nested_path() {
    let root = crate::shared::test_dir("files-search-posix");
    let _cleanup = CleanupDir(root.clone());
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(root.join("src/needle.txt"), "nested").unwrap();
    std::fs::write(root.join(r"src\needle.txt"), "literal").unwrap();
    let app = make_app(&root, &root, false, opencode::Native::test_connection(([127, 0, 0, 1], 9).into()));
    let id = add_workspace(&app, &root);
    let (base, server) = spawn_router(app).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let search = format!("{base}/api/workspaces/{id}/files/search?q=needle");
    let rows = client.get(search).send().await.unwrap().json::<Vec<Value>>().await.unwrap();
    server.abort();
    assert_eq!(rows.iter().filter(|row| row["path"] == "src/needle.txt").count(), 1);
    assert!(rows.iter().any(|row| row["path"] == r"src\needle.txt"));
    for row in rows {
        let path = root.join(row["path"].as_str().unwrap());
        assert_eq!(row["absolutePath"], path.to_str().unwrap());
        assert_eq!(path.file_name().unwrap().to_str(), row["name"].as_str());
        assert_eq!(std::fs::metadata(path).unwrap().len(), row["size"].as_u64().unwrap());
    }
}

#[tokio::test]
#[cfg(unix)]
async fn workspace_listing_paths_preview_the_file_that_was_listed() {
    let root = crate::shared::test_dir("files-list-posix");
    let _cleanup = CleanupDir(root.clone());
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(root.join("src/note.txt"), "nested").unwrap();
    std::fs::write(root.join(r"src\note.txt"), "literal").unwrap();
    std::fs::write(root.join("normal.txt"), "normal").unwrap();
    let app = make_app(&root, &root, false, opencode::Native::test_connection(([127, 0, 0, 1], 9).into()));
    let id = add_workspace(&app, &root);
    let (base, server) = spawn_router(app).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let files = format!("{base}/api/workspaces/{id}/files");
    let rows = client.get(&files).send().await.unwrap().json::<Vec<Value>>().await.unwrap();
    assert!(rows.iter().any(|row| row["path"] == "normal.txt"));
    assert!(rows.iter().any(|row| row["path"] == r"src\note.txt"));
    for row in rows.iter().filter(|row| row["type"] == "file") {
        let query = [("path", row["path"].as_str().unwrap())];
        let preview = client.get(format!("{files}/preview")).query(&query).send().await.unwrap();
        let data = preview.json::<Value>().await.unwrap();
        let bytes = STANDARD.decode(data["contents"].as_str().unwrap()).unwrap();
        assert_eq!(bytes, std::fs::read(root.join(row["name"].as_str().unwrap())).unwrap());
        let save = client
            .put(format!("{files}/content"))
            .query(&query)
            .json(&json!({"contents": "edited", "expectedVersion": data["version"]}))
            .send()
            .await
            .unwrap();
        assert_eq!(save.status(), Status::NO_CONTENT);
        let absolute = [("path", row["absolutePath"].as_str().unwrap())];
        let read = client.get(format!("{files}/content")).query(&absolute).send().await.unwrap();
        assert_eq!(read.json::<Value>().await.unwrap()["contents"], "edited");
    }
    assert_eq!(std::fs::read(root.join(r"src\note.txt")).unwrap(), b"edited");
    assert_eq!(std::fs::read(root.join("src/note.txt")).unwrap(), b"nested");
    let browser = format!("{base}/api/filesystem");
    let listing = client.get(&browser).send().await.unwrap().json::<Value>().await.unwrap();
    let row = listing["entries"].as_array().unwrap().iter().find(|row| row["name"] == r"src\note.txt").unwrap();
    let query = [("path", row["path"].as_str().unwrap())];
    let read = client.get(format!("{browser}/files/content")).query(&query).send().await.unwrap();
    assert_eq!(read.json::<Value>().await.unwrap()["contents"], "edited");
    server.abort();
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

    let app = make_app(&data_dir, &dir, false, opencode::Native::test_connection(([127, 0, 0, 1], 9).into()));
    let id = add_workspace(&app, &ws_dir);
    let config_path = app.settings.location.config.clone();
    let (base, server) = spawn_router(app).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let files_url = format!("{base}/api/workspaces/{id}/files");
    let search_url = format!("{base}/api/workspaces/{id}/files/search");

    // Default (`respectGitignore` unset -> false): gitignored files and folders stay visible.
    let before_list = client.get(&files_url).send().await.unwrap().json::<Vec<Value>>().await.unwrap();
    let names = |rows: &[Value]| -> Vec<&str> { rows.iter().filter_map(|r| r["name"].as_str()).collect() };
    assert!(names(&before_list).contains(&"ignored_dir"));
    assert!(names(&before_list).contains(&"debug.log"));
    assert!(names(&before_list).contains(&".env"));
    let before_search = client
        .get(&search_url)
        .query(&[("q", "needle")])
        .send()
        .await
        .unwrap()
        .json::<Vec<Value>>()
        .await
        .unwrap();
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
    let env_content = client
        .get(format!("{files_url}/content"))
        .query(&[("path", ".env")])
        .send()
        .await
        .unwrap();
    assert_eq!(env_content.status(), Status::OK);

    // `@` search hides gitignored files, while `.ignore` negation `!.env` re-includes `.env`.
    let after_search = client
        .get(&search_url)
        .query(&[("q", "needle")])
        .send()
        .await
        .unwrap()
        .json::<Vec<Value>>()
        .await
        .unwrap();
    assert!(!after_search.iter().any(|r| r["path"] == "ignored_dir/hidden-needle.txt"));
    assert!(after_search.iter().any(|r| r["path"] == "visible_dir/shown-needle.txt"));
    let env_search = client
        .get(&search_url)
        .query(&[("q", ".env")])
        .send()
        .await
        .unwrap()
        .json::<Vec<Value>>()
        .await
        .unwrap();
    assert!(env_search.iter().any(|r| r["path"] == ".env"), "{env_search:?}");

    server.abort();
}

#[tokio::test]
async fn workspace_content_reads_text_binary_and_rejects_invalid_requests() {
    let dir = crate::shared::test_dir("files-content-ws");
    let _cleanup = CleanupDir(dir.clone());
    let root_dir = dunce::canonicalize(&dir).unwrap();
    let ws_dir = root_dir.join("project");
    let sub_dir = ws_dir.join("nested");
    let git_dir = ws_dir.join(".git");
    std::fs::create_dir_all(&sub_dir).unwrap();
    std::fs::create_dir_all(&git_dir).unwrap();

    std::fs::write(root_dir.join("outside.txt"), "top secret\n").unwrap();
    std::fs::write(git_dir.join("config"), "[core]\n").unwrap();
    std::fs::write(sub_dir.join("étude.txt"), "héllo wörld\n").unwrap();
    let binary_bytes: Vec<u8> = vec![0x89, 0x50, 0x4E, 0x47, 0x00, 0xFF, 0xFE, 0x42];
    std::fs::write(ws_dir.join("image.bin"), &binary_bytes).unwrap();
    let exact_max = std::fs::File::create(ws_dir.join("exact-max.bin")).unwrap();
    exact_max.set_len(MAX as u64).unwrap();
    drop(exact_max);
    let oversized = std::fs::File::create(ws_dir.join("too-big.bin")).unwrap();
    oversized.set_len(MAX as u64 + 1).unwrap();
    drop(oversized);

    let git_alias = ws_dir.join("gitalias");
    make_dir_link(&git_alias, &git_dir);

    let app = make_app(&root_dir, &root_dir, false, opencode::Native::test_connection(([127, 0, 0, 1], 9).into()));
    let id = add_workspace(&app, &ws_dir);
    let (base, server) = spawn_router(app).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let ws_url = format!("{base}/api/workspaces/{id}/files/content");

    // 1. Default UTF-8 text read with Unicode path & content.
    let text_res = client.get(&ws_url).query(&[("path", "nested/étude.txt")]).send().await.unwrap();
    assert_eq!(text_res.status(), Status::OK);
    let text_body: Value = text_res.json().await.unwrap();
    assert_eq!(
        text_body,
        json!({
            "workspaceId": id.to_string(),
            "relativePath": "nested/étude.txt",
            "contents": "héllo wörld\n",
            "encoding": "utf-8",
        })
    );

    // 2. Binary file with base64 encoding round-trips exact raw bytes.
    let bin_res = client.get(&ws_url).query(&[("path", "image.bin"), ("encoding", "base64")]).send().await.unwrap();
    assert_eq!(bin_res.status(), Status::OK);
    let bin_body: Value = bin_res.json().await.unwrap();
    assert_eq!(bin_body["encoding"], "base64");
    assert_eq!(STANDARD.decode(bin_body["contents"].as_str().unwrap()).unwrap(), binary_bytes);

    // 3. Binary file with default UTF-8 encoding decodes lossily (like Node buffer.toString("utf-8")).
    let lossy_res = client.get(&ws_url).query(&[("path", "image.bin")]).send().await.unwrap();
    assert_eq!(lossy_res.status(), Status::OK);
    let lossy_body: Value = lossy_res.json().await.unwrap();
    assert_eq!(lossy_body["encoding"], "utf-8");
    assert_eq!(lossy_body["contents"], String::from_utf8_lossy(&binary_bytes).as_ref());

    // 4. Missing or empty path, invalid encoding, blank directory -> 400 JSON.
    assert_eq!(client.get(&ws_url).send().await.unwrap().status(), Status::BAD_REQUEST);
    assert_eq!(client.get(&ws_url).query(&[("path", "")]).send().await.unwrap().status(), Status::BAD_REQUEST);
    assert_eq!(
        client.get(&ws_url).query(&[("path", "image.bin"), ("encoding", "hex")]).send().await.unwrap().status(),
        Status::BAD_REQUEST
    );
    assert_eq!(
        client.get(&ws_url).query(&[("path", "image.bin"), ("directory", "   ")]).send().await.unwrap().status(),
        Status::BAD_REQUEST
    );

    // 5. Unknown workspace -> 404.
    let missing_ws = client
        .get(format!("{base}/api/workspaces/{}/files/content", Uuid::new_v4()))
        .query(&[("path", "image.bin")])
        .send()
        .await
        .unwrap();
    assert_eq!(missing_ws.status(), Status::NOT_FOUND);

    // 6. Path traversal, outside absolute path, `.git`, and symlink into `.git` -> 400.
    let outside_abs = root_dir.join("outside.txt").to_string_lossy().into_owned();
    for bad in ["../outside.txt", "nested/../../outside.txt", &outside_abs, ".git/config", "gitalias/config"] {
        let res = client.get(&ws_url).query(&[("path", bad)]).send().await.unwrap();
        assert_eq!(res.status(), Status::BAD_REQUEST, "expected 400 for {bad}");
    }

    // 7. Non-existent file and directory path -> 400.
    assert_eq!(
        client.get(&ws_url).query(&[("path", "missing.txt")]).send().await.unwrap().status(),
        Status::BAD_REQUEST
    );
    let dir_res = client.get(&ws_url).query(&[("path", "nested")]).send().await.unwrap();
    assert_eq!(dir_res.status(), Status::BAD_REQUEST);
    assert_eq!(dir_res.json::<Value>().await.unwrap()["error"], "Selected path is not a file");

    // 8. Size limit: exact 5 MiB succeeds; 5 MiB + 1 rejected with 400 and code `file_too_large`.
    let exact_res =
        client.get(&ws_url).query(&[("path", "exact-max.bin"), ("encoding", "base64")]).send().await.unwrap();
    assert_eq!(exact_res.status(), Status::OK);
    let big_res = client.get(&ws_url).query(&[("path", "too-big.bin")]).send().await.unwrap();
    assert_eq!(big_res.status(), Status::BAD_REQUEST);
    assert_eq!(
        big_res.json::<Value>().await.unwrap(),
        json!({ "error": "Selected file is too large to attach", "code": "file_too_large" })
    );

    // 9. Existing PUT /api/workspaces/{id}/files/content stays intact alongside GET.
    let put_res = client
        .put(&ws_url)
        .query(&[("path", "written.txt")])
        .json(&json!({ "contents": "saved via put" }))
        .send()
        .await
        .unwrap();
    assert_eq!(put_res.status(), Status::NO_CONTENT);
    let reread: Value =
        client.get(&ws_url).query(&[("path", "written.txt")]).send().await.unwrap().json().await.unwrap();
    assert_eq!(reread["contents"], "saved via put");

    remove_dir_link(&git_alias);
    server.abort();
}

#[tokio::test]
async fn workspace_content_resolves_linked_worktree_and_rejects_unknown_slug() {
    let _serial = crate::git::test_git_serial().await;
    let dir = crate::shared::test_dir("files-content-wt");
    let _cleanup = CleanupDir(dir.clone());
    let root_dir = dunce::canonicalize(&dir).unwrap();
    let repo_dir = root_dir.join("repo");
    let plain_dir = root_dir.join("plain");
    let linked_dir = root_dir.join("wt-feature");
    std::fs::create_dir_all(&repo_dir).unwrap();
    std::fs::create_dir_all(&plain_dir).unwrap();
    std::fs::write(plain_dir.join("note.txt"), "plain\n").unwrap();

    let git = |cwd: &Path, args: &[&str]| {
        let cwd = cwd.to_path_buf();
        let args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
        async move {
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let out = crate::git::command(&cwd, &refs).output().await.unwrap();
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        }
    };

    git(&repo_dir, &["init", "-b", "main"]).await;
    git(&repo_dir, &["config", "user.email", "test@example.com"]).await;
    git(&repo_dir, &["config", "user.name", "Test User"]).await;
    std::fs::write(repo_dir.join("shared.txt"), "from-root\n").unwrap();
    git(&repo_dir, &["add", "shared.txt"]).await;
    git(&repo_dir, &["commit", "-m", "initial"]).await;
    git(&repo_dir, &["worktree", "add", "-b", "feature", linked_dir.to_str().unwrap()]).await;
    let linked_dir = dunce::canonicalize(&linked_dir).unwrap();
    std::fs::write(linked_dir.join("shared.txt"), "from-linked\n").unwrap();

    #[derive(Clone)]
    struct NativeFixture {
        repo: PathBuf,
        linked: PathBuf,
    }
    async fn fake_native(State(f): State<NativeFixture>, req: Request) -> Response {
        match (req.method().clone(), req.uri().path()) {
            (Method::GET, "/api/location") => Json(json!({
                "directory": f.repo,
                "project": { "id": "prj_wt", "directory": f.repo, "canonical": f.repo }
            }))
            .into_response(),
            (Method::GET, "/api/worktree") => {
                Json(json!([{ "directory": f.repo }, { "directory": f.linked }])).into_response()
            }
            (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
            _ => Status::NOT_FOUND.into_response(),
        }
    }

    let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native_addr = native_listener.local_addr().unwrap();
    let native_fixture = NativeFixture { repo: repo_dir.clone(), linked: linked_dir.clone() };
    let native_server = tokio::spawn(async move {
        let router = Router::new().fallback(any(fake_native)).with_state(native_fixture);
        let _ = axum::serve(native_listener, router).await;
    });

    let app = make_app(&root_dir, &root_dir, false, opencode::Native::test_connection(native_addr));
    let repo_id = add_workspace(&app, &repo_dir);
    let plain_id = add_workspace(&app, &plain_dir);
    let linked_slug = crate::worktrees::linked::http_read(
        &app,
        &app.workspace(&repo_id.to_string()).unwrap(),
        crate::worktrees::linked::ReadMode::Fresh,
    )
    .await
    .unwrap()
    .snapshot
    .catalogue()
    .unwrap()
    .trees
    .iter()
    .find(|t| t.slug != "root")
    .unwrap()
    .slug
    .clone();
    let (base, server) = spawn_router(app).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let repo_url = format!("{base}/api/workspaces/{repo_id}/files/content");

    // 1. Default and `worktree=root` read from root checkout.
    let root_body: Value = client
        .get(&repo_url)
        .query(&[("path", "shared.txt"), ("worktree", "root")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(root_body["contents"], "from-root\n");

    // 2. `worktree=<linked_slug>` reads from the linked worktree.
    let wt_res = client
        .get(&repo_url)
        .query(&[("path", "shared.txt"), ("worktree", linked_slug.as_str())])
        .send()
        .await
        .unwrap();
    assert_eq!(wt_res.status(), Status::OK);
    let wt_body: Value = wt_res.json().await.unwrap();
    assert_eq!(wt_body["contents"], "from-linked\n");

    // 3. `directory` targeting linked worktree also reads from it.
    let dir_res = client
        .get(&repo_url)
        .query(&[("path", "shared.txt"), ("directory", linked_dir.to_str().unwrap())])
        .send()
        .await
        .unwrap();
    assert_eq!(dir_res.status(), Status::OK);
    assert_eq!(dir_res.json::<Value>().await.unwrap()["contents"], "from-linked\n");

    // 4. Unknown worktree slug -> 404 Worktree not found.
    let unknown_wt =
        client.get(&repo_url).query(&[("path", "shared.txt"), ("worktree", "nonexistent")]).send().await.unwrap();
    assert_eq!(unknown_wt.status(), Status::NOT_FOUND);
    assert_eq!(unknown_wt.json::<Value>().await.unwrap()["error"], "Worktree not found");

    // 5. Non-git workspace with linked worktree slug -> 400 Workspace is not a Git repository.
    let non_git = client
        .get(format!("{base}/api/workspaces/{plain_id}/files/content"))
        .query(&[("path", "note.txt"), ("worktree", "feature")])
        .send()
        .await
        .unwrap();
    assert_eq!(non_git.status(), Status::BAD_REQUEST);
    assert_eq!(non_git.json::<Value>().await.unwrap()["error"], "Workspace is not a Git repository");

    server.abort();
    native_server.abort();
}

#[tokio::test]
async fn filesystem_content_restricted_reads_files_and_rejects_escapes_and_oversized() {
    let dir = crate::shared::test_dir("files-content-fs-restricted");
    let _cleanup = CleanupDir(dir.clone());
    let base_dir = dunce::canonicalize(&dir).unwrap();
    let root_dir = base_dir.join("root");
    let sub_dir = root_dir.join("sub");
    let outside_dir = base_dir.join("outside");
    std::fs::create_dir_all(&sub_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    std::fs::write(sub_dir.join("hello.txt"), "hello fs\n").unwrap();
    let binary_bytes: Vec<u8> = vec![0x00, 0x01, 0x7F, 0x80, 0xFF, 0xAB];
    std::fs::write(root_dir.join("blob.bin"), &binary_bytes).unwrap();
    std::fs::write(outside_dir.join("secret.txt"), "outside secret\n").unwrap();
    let oversized = std::fs::File::create(root_dir.join("large.sqlite")).unwrap();
    oversized.set_len(MAX as u64 + 1).unwrap();
    drop(oversized);

    let escape_link = root_dir.join("escape");
    let internal_link = root_dir.join("internal");
    make_dir_link(&escape_link, &outside_dir);
    make_dir_link(&internal_link, &sub_dir);

    let app = make_app(&base_dir, &root_dir, false, opencode::Native::test_connection(([127, 0, 0, 1], 9).into()));
    let (base, server) = spawn_router(app).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let fs_url = format!("{base}/api/filesystem/files/content");

    // 1. Relative text read returns path, contents, encoding, and sha256 version.
    let res = client.get(&fs_url).query(&[("path", "sub/hello.txt")]).send().await.unwrap();
    assert_eq!(res.status(), Status::OK);
    let body: Value = res.json().await.unwrap();
    assert_eq!(
        body,
        json!({
            "path": "sub/hello.txt",
            "contents": "hello fs\n",
            "encoding": "utf-8",
            "version": version(b"hello fs\n"),
        })
    );

    // 2. Absolute path inside root and internal symlink inside root are admitted.
    let inside_abs = sub_dir.join("hello.txt").to_string_lossy().into_owned();
    let abs_res = client.get(&fs_url).query(&[("path", inside_abs.as_str())]).send().await.unwrap();
    assert_eq!(abs_res.status(), Status::OK);
    assert_eq!(abs_res.json::<Value>().await.unwrap()["contents"], "hello fs\n");

    let int_res = client.get(&fs_url).query(&[("path", "internal/hello.txt")]).send().await.unwrap();
    assert_eq!(int_res.status(), Status::OK);
    assert_eq!(int_res.json::<Value>().await.unwrap()["contents"], "hello fs\n");

    // 3. Binary file with base64 encoding.
    let bin_res = client.get(&fs_url).query(&[("path", "blob.bin"), ("encoding", "base64")]).send().await.unwrap();
    assert_eq!(bin_res.status(), Status::OK);
    let bin_body: Value = bin_res.json().await.unwrap();
    assert_eq!(bin_body["encoding"], "base64");
    assert_eq!(bin_body["version"], version(&binary_bytes));
    assert_eq!(STANDARD.decode(bin_body["contents"].as_str().unwrap()).unwrap(), binary_bytes);

    // 4. Missing/empty path and invalid encoding -> 400 text/plain.
    for query in [vec![], vec![("path", "")], vec![("path", "blob.bin"), ("encoding", "latin1")]] {
        let bad = client.get(&fs_url).query(&query).send().await.unwrap();
        assert_eq!(bad.status(), Status::BAD_REQUEST);
        assert!(bad.headers()[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/plain"));
    }

    // 5. Path traversal, outside absolute path, and symlink/junction escape (existing & missing target) -> 400 text/plain.
    let outside_abs = outside_dir.join("secret.txt").to_string_lossy().into_owned();
    for bad in [
        "../outside/secret.txt",
        "sub/../../outside/secret.txt",
        outside_abs.as_str(),
        "escape/secret.txt",
        "escape/nonexistent.txt",
    ] {
        let res = client.get(&fs_url).query(&[("path", bad)]).send().await.unwrap();
        assert_eq!(res.status(), Status::BAD_REQUEST, "expected 400 for {bad}");
        assert!(res.headers()[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/plain"));
        assert_eq!(res.text().await.unwrap(), "Access outside of root is not allowed", "for {bad}");
    }

    // 6. Missing file inside root -> 400 text/plain (ENOENT).
    let missing = client.get(&fs_url).query(&[("path", "missing.txt")]).send().await.unwrap();
    assert_eq!(missing.status(), Status::BAD_REQUEST);
    assert!(missing.text().await.unwrap().contains("ENOENT"));

    // 7. Directory path (including root `.`) -> 400 text/plain ("Selected path is not a file").
    for dir_path in ["sub", ".", "./", "/"] {
        let dir_res = client.get(&fs_url).query(&[("path", dir_path)]).send().await.unwrap();
        assert_eq!(dir_res.status(), Status::BAD_REQUEST, "for {dir_path}");
        assert_eq!(dir_res.text().await.unwrap(), "Selected path is not a file", "for {dir_path}");
    }

    // 8. Oversized file (> 5 MiB) -> 400 text/plain matching Node responsiveness test.
    let big = client.get(&fs_url).query(&[("path", "large.sqlite")]).send().await.unwrap();
    assert_eq!(big.status(), Status::BAD_REQUEST);
    assert!(big.headers()[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/plain"));
    assert_eq!(big.text().await.unwrap(), "Selected file is too large to attach");

    remove_dir_link(&escape_link);
    remove_dir_link(&internal_link);
    server.abort();
}

#[tokio::test]
async fn filesystem_content_unrestricted_reads_local_absolute_and_rejects_unc_and_devices() {
    let dir = crate::shared::test_dir("files-content-fs-unrestricted");
    let _cleanup = CleanupDir(dir.clone());
    let base_dir = dunce::canonicalize(&dir).unwrap();
    let root_dir = base_dir.join("root");
    let outside_dir = base_dir.join("outside");
    std::fs::create_dir_all(&root_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();
    let outside_file = outside_dir.join("data.txt");
    std::fs::write(&outside_file, "unrestricted ok\n").unwrap();

    let app = make_app(&base_dir, &root_dir, true, opencode::Native::test_connection(([127, 0, 0, 1], 9).into()));
    let (base, server) = spawn_router(app).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let fs_url = format!("{base}/api/filesystem/files/content");

    // 1. Reading a local absolute file outside `app.root` succeeds in unrestricted mode.
    let outside_str = outside_file.to_string_lossy().into_owned();
    let ok = client.get(&fs_url).query(&[("path", outside_str.as_str())]).send().await.unwrap();
    assert_eq!(ok.status(), Status::OK);
    let body: Value = ok.json().await.unwrap();
    assert_eq!(body["path"], outside_str);
    assert_eq!(body["contents"], "unrestricted ok\n");
    assert_eq!(body["encoding"], "utf-8");
    assert_eq!(body["version"], version(b"unrestricted ok\n"));

    // 2. UNC paths are refused without touching the network.
    for bad in [r"\\server\share\file.txt", "//server/share/file.txt", r"\\"] {
        let res = client.get(&fs_url).query(&[("path", bad)]).send().await.unwrap();
        assert_eq!(res.status(), Status::BAD_REQUEST, "expected 400 for {bad}");
    }

    // 3. Windows drives root and reserved device names are refused.
    #[cfg(windows)]
    {
        let drives = client.get(&fs_url).query(&[("path", browse::DRIVES)]).send().await.unwrap();
        assert_eq!(drives.status(), Status::BAD_REQUEST);
        assert_eq!(drives.text().await.unwrap(), "Selected path is not a file");

        for dev in [r"C:\NUL", r"C:\Windows\CON", r"\\.\pipe\test"] {
            let res = client.get(&fs_url).query(&[("path", dev)]).send().await.unwrap();
            assert_eq!(res.status(), Status::BAD_REQUEST, "expected 400 for {dev}");
        }
    }

    server.abort();
}

#[test]
fn link_target_validation_rejects_unc_pipes_devices_and_out_of_root_without_io() {
    let root = Path::new(if cfg!(windows) { r"C:\sandbox\root" } else { "/sandbox/root" });

    // UNC, named pipes, verbatim non-local targets, and NUL bytes are always rejected in both modes.
    for target in [
        r"\\attacker\share\secret.txt",
        r"\\?\UNC\attacker\share\secret.txt",
        "//attacker/share/secret.txt",
        r"\\.\pipe\evil",
        r"\\?\pipe\evil",
        r"\\?\GLOBALROOT\Device\HarddiskVolume1\secret.txt",
        r"\\?\Volume{00000000-0000-0000-0000-000000000000}\secret.txt",
        "bad\0target",
        "",
    ] {
        assert!(
            matches!(parse_link_target(Path::new(target), Some(root)), Err(FsReadError::OutsideRoot)),
            "restricted mode must reject {target:?} as OutsideRoot"
        );
        assert!(
            matches!(parse_link_target(Path::new(target), None), Err(FsReadError::Message(NOT_LOCAL_FILE_MESSAGE))),
            "unrestricted mode must reject {target:?} as not local"
        );
    }

    #[cfg(windows)]
    {
        for target in [
            r"\??\pipe\evil",
            r"C:\Windows\CON",
            r"C:\NUL.txt",
            r"C:\sandbox\root\file.txt:ads",
            r"C:relative.txt",
            r"\root-relative.txt",
        ] {
            assert!(
                matches!(parse_link_target(Path::new(target), Some(root)), Err(FsReadError::OutsideRoot)),
                "restricted mode must reject Windows target {target:?}"
            );
            assert!(
                matches!(parse_link_target(Path::new(target), None), Err(FsReadError::Message(NOT_LOCAL_FILE_MESSAGE))),
                "unrestricted mode must reject Windows target {target:?}"
            );
        }
        for outside in [r"C:\other\secret.txt", r"C:\sandbox\root\..\other\secret.txt", r"C:\sandbox\other\..\root\x"] {
            assert!(
                matches!(parse_link_target(Path::new(outside), Some(root)), Err(FsReadError::OutsideRoot)),
                "restricted mode must reject outside target {outside:?}"
            );
        }
        assert!(parse_link_target(Path::new(r"\\?\C:\sandbox\root\sub\ok.txt"), Some(root)).is_ok());
    }

    #[cfg(not(windows))]
    {
        for outside in ["/other/secret.txt", "/sandbox/root/../other/secret.txt", "/sandbox/other/../root/x"] {
            assert!(
                matches!(parse_link_target(Path::new(outside), Some(root)), Err(FsReadError::OutsideRoot)),
                "restricted mode must reject outside target {outside:?}"
            );
        }
        assert!(parse_link_target(Path::new("/sandbox/root/sub/ok.txt"), Some(root)).is_ok());
    }
}

#[tokio::test]
async fn filesystem_content_rejects_symlink_loops_dangling_links_and_chained_escapes() {
    let dir = crate::shared::test_dir("files-content-link-guards");
    let _cleanup = CleanupDir(dir.clone());
    let base_dir = dunce::canonicalize(&dir).unwrap();
    let root_dir = base_dir.join("root");
    let outside_dir = base_dir.join("outside");
    std::fs::create_dir_all(&root_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();
    std::fs::write(outside_dir.join("secret.txt"), "secret\n").unwrap();

    // Chained escape: root/hop1 -> root/hop2 -> outside
    let hop2 = root_dir.join("hop2");
    let hop1 = root_dir.join("hop1");
    make_dir_link(&hop2, &outside_dir);
    make_dir_link(&hop1, &hop2);

    // 2-node symlink/junction loop: root/loop_a <-> root/loop_b
    let loop_a = root_dir.join("loop_a");
    let loop_b = root_dir.join("loop_b");
    make_dir_link(&loop_a, &loop_b);
    make_dir_link(&loop_b, &loop_a);

    // Dangling link inside root: root/dangling -> root/missing-target
    let dangling = root_dir.join("dangling");
    make_dir_link(&dangling, &root_dir.join("missing-target"));

    // Optional on-disk file symlinks targeting UNC / pipe paths (always works on Unix, works on Windows with Developer Mode).
    let unc_link = root_dir.join("unc-link.txt");
    let pipe_link = root_dir.join("pipe-link.txt");
    let made_unc_link = {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(r"\\attacker\share\secret.txt", &unc_link).is_ok()
                && std::os::unix::fs::symlink(r"\\.\pipe\evil", &pipe_link).is_ok()
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_file(r"\\attacker\share\secret.txt", &unc_link).is_ok()
                && std::os::windows::fs::symlink_file(r"\\.\pipe\evil", &pipe_link).is_ok()
        }
    };

    // Restricted router
    let restricted_app =
        make_app(&base_dir, &root_dir, false, opencode::Native::test_connection(([127, 0, 0, 1], 9).into()));
    let (r_base, r_server) = spawn_router(restricted_app).await;
    // Unrestricted router
    let unrestricted_app =
        make_app(&base_dir, &root_dir, true, opencode::Native::test_connection(([127, 0, 0, 1], 9).into()));
    let (u_base, u_server) = spawn_router(unrestricted_app).await;

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let r_url = format!("{r_base}/api/filesystem/files/content");
    let u_url = format!("{u_base}/api/filesystem/files/content");

    // 1. Chained escape, loop, and dangling link all fail with OutsideRoot in restricted mode (no EPERM/ENOENT leak).
    for bad in ["hop1/secret.txt", "hop1/missing.txt", "loop_a/file.txt", "dangling/file.txt"] {
        let res = client.get(&r_url).query(&[("path", bad)]).send().await.unwrap();
        assert_eq!(res.status(), Status::BAD_REQUEST, "restricted expected 400 for {bad}");
        assert_eq!(res.text().await.unwrap(), OUTSIDE_ROOT_MESSAGE, "restricted for {bad}");
    }

    // 2. Loop in unrestricted mode hits hop cap cleanly without hanging.
    let loop_abs = loop_a.join("file.txt").to_string_lossy().into_owned();
    let loop_res = client.get(&u_url).query(&[("path", loop_abs.as_str())]).send().await.unwrap();
    assert_eq!(loop_res.status(), Status::BAD_REQUEST);
    assert_eq!(loop_res.text().await.unwrap(), TOO_MANY_LINKS_MESSAGE);

    // 3. On-disk UNC/pipe symlinks are rejected before touching any external target in both modes.
    if made_unc_link {
        for (name, path) in [("unc-link.txt", &unc_link), ("pipe-link.txt", &pipe_link)] {
            let r_res = client.get(&r_url).query(&[("path", name)]).send().await.unwrap();
            assert_eq!(r_res.status(), Status::BAD_REQUEST);
            assert_eq!(r_res.text().await.unwrap(), OUTSIDE_ROOT_MESSAGE);

            let abs = path.to_string_lossy().into_owned();
            let u_res = client.get(&u_url).query(&[("path", abs.as_str())]).send().await.unwrap();
            assert_eq!(u_res.status(), Status::BAD_REQUEST);
            assert_eq!(u_res.text().await.unwrap(), NOT_LOCAL_FILE_MESSAGE);
        }
    }

    // 4. On Unix, a symlink pointing into an unreadable out-of-root directory returns OutsideRoot (never EPERM).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked_out = base_dir.join("locked-outside");
        std::fs::create_dir_all(&locked_out).unwrap();
        std::fs::write(locked_out.join("secret.txt"), "locked\n").unwrap();
        std::fs::set_permissions(&locked_out, std::fs::Permissions::from_mode(0o000)).unwrap();
        let locked_link = root_dir.join("locked-escape");
        make_dir_link(&locked_link, &locked_out);

        let res = client.get(&r_url).query(&[("path", "locked-escape/secret.txt")]).send().await.unwrap();
        assert_eq!(res.status(), Status::BAD_REQUEST);
        assert_eq!(res.text().await.unwrap(), OUTSIDE_ROOT_MESSAGE);

        remove_dir_link(&locked_link);
        let _ = std::fs::set_permissions(&locked_out, std::fs::Permissions::from_mode(0o700));
    }

    remove_dir_link(&hop1);
    remove_dir_link(&hop2);
    remove_dir_link(&loop_a);
    remove_dir_link(&loop_b);
    remove_dir_link(&dangling);
    let _ = std::fs::remove_file(&unc_link);
    let _ = std::fs::remove_file(&pipe_link);
    r_server.abort();
    u_server.abort();
}

#[cfg(windows)]
#[tokio::test]
async fn workspace_content_handles_mixed_case_absolute_path_inside_spawn_blocking() {
    let dir = crate::shared::test_dir("files-content-ws-case");
    let _cleanup = CleanupDir(dir.clone());
    let root_dir = dunce::canonicalize(&dir).unwrap();
    let ws_dir = root_dir.join("Project");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let file = ws_dir.join("note.txt");
    std::fs::write(&file, "mixed case ok\n").unwrap();

    let app = make_app(&root_dir, &root_dir, false, opencode::Native::test_connection(([127, 0, 0, 1], 9).into()));
    let id = add_workspace(&app, &ws_dir);
    let (base, server) = spawn_router(app).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let ws_url = format!("{base}/api/workspaces/{id}/files/content");

    // Flip drive-letter and folder casing so `workspace_path` enters its `dunce::canonicalize` ancestor branch.
    let swapped = file.to_string_lossy().replace('\\', "/").to_lowercase();
    let res = client.get(&ws_url).query(&[("path", swapped.as_str())]).send().await.unwrap();
    assert_eq!(res.status(), Status::OK);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["contents"], "mixed case ok\n");

    server.abort();
}
