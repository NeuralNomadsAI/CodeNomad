use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use axum::{Router, extract::Query, routing::get, routing::post};

use super::*;

#[derive(Default)]
struct Mock {
    loaded: Vec<String>,
    forms: HashMap<String, Vec<Value>>,
    permissions: HashMap<String, Vec<Value>>,
    slow: Option<String>,
    listed: Vec<String>,
}
type Daemon = Arc<Mutex<Mock>>;

/// A project of two checkouts, its repository and a worktree, behind the handler of the route.
struct Project {
    app: Shared,
    id: uuid::Uuid,
    repo: String,
    worktree: String,
    foreign: String,
    daemon: Daemon,
}

async fn list(State(daemon): State<Daemon>, Query(query): Query<HashMap<String, String>>, forms: bool) -> Json<Value> {
    let directory = query["location[directory]"].clone();
    let slow = {
        let mut mock = daemon.lock().unwrap();
        mock.listed.push(directory.clone());
        mock.slow.as_ref() == Some(&directory)
    };
    if slow {
        std::future::pending::<()>().await;
    }
    let mock = daemon.lock().unwrap();
    let rows = if forms { &mock.forms } else { &mock.permissions };
    Json(json!({ "location": { "directory": directory }, "data": rows.get(&directory).cloned().unwrap_or_default() }))
}

async fn project(name: &str) -> Project {
    let base = crate::shared::test_dir(name);
    let (repo, worktree) = (base.join("repo"), base.join("wt"));
    std::fs::create_dir_all(&repo).unwrap();
    let add = ["worktree", "add", "--quiet", worktree.to_str().unwrap(), "-b", "wt-branch"];
    for args in [
        &["init", "--quiet"][..],
        &["config", "user.email", "test@example.com"],
        &["config", "user.name", "Test"],
        &["commit", "--allow-empty", "-m", "init"],
        &add,
    ] {
        assert_eq!(crate::git::run(&repo, args, 4096).await.unwrap().code, 0);
    }
    let text = |path: &Path| crate::fs_util::paths::canonicalize(path).unwrap().to_string_lossy().into_owned();
    let (repo, worktree, foreign) = (text(&repo), text(&worktree), text(&crate::shared::test_dir("pending-foreign")));
    let daemon = Daemon::default();
    daemon.lock().unwrap().loaded = vec![repo.clone(), worktree.clone(), foreign.clone()];

    let located = repo.clone();
    let trees = json!([{ "directory": repo }, { "directory": worktree }]);
    let router = Router::new()
        .route(
            "/api/location",
            get(move |Query(query): Query<HashMap<String, String>>| {
                let repo = located.clone();
                let directory = query.get("location[directory]").cloned().unwrap_or_else(|| repo.clone());
                async move {
                    Json(json!({ "directory": directory,
                        "project": { "id": "project_test", "directory": repo, "canonical": repo } }))
                }
            }),
        )
        .route("/api/worktree", get(move || std::future::ready(Json(trees.clone()))))
        .route("/api/worktree/refresh", post(|| async { Status::NO_CONTENT }))
        .route(
            "/api/debug/location",
            get(|State(daemon): State<Daemon>| async move {
                let loaded = daemon.lock().unwrap().loaded.clone();
                Json(loaded.into_iter().map(|directory| json!({ "directory": directory })).collect::<Vec<_>>())
            }),
        )
        .route("/api/form", get(|state: State<Daemon>, query: Query<HashMap<String, String>>| list(state, query, true)))
        .route(
            "/api/permission/request",
            get(|state: State<Daemon>, query: Query<HashMap<String, String>>| list(state, query, false)),
        )
        .with_state(daemon.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "opencode".into(),
        password: None,
        file: None,
        cookie: "cn".into(),
        token: false,
        skip: true,
        managed_local: false,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        base.join("config.yaml").to_str().unwrap(),
    ));
    let app = Arc::new(crate::App::new(
        auth,
        0,
        base.clone(),
        base.clone(),
        false,
        settings,
        Value::Null,
        crate::opencode::Native::test_connection(addr),
        PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    let id = uuid::Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id,
        request_id: None,
        path: PathBuf::from(&repo),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({ "directory": repo }),
        temporary: None,
    });
    Project { app, id, repo, worktree, foreign, daemon }
}

impl Project {
    /// The answer for both checkouts: the repository first, then the worktree.
    async fn pending(&self) -> (Value, Value) {
        let pairs = [("directories", &self.repo), ("directories", &self.worktree)];
        let url = reqwest::Url::parse_with_params("http://localhost/", &pairs).unwrap();
        let response = snapshot(
            State(self.app.clone()),
            Route(self.id.to_string()),
            RawQuery(url.query().map(str::to_owned)),
            Extension(CancellationToken::new()),
        )
        .await;
        assert_eq!(response.status(), Status::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["supported"], true);
        let of = |directory: &str| {
            body["directories"].as_array().unwrap().iter().find(|d| d["directory"] == directory).unwrap().clone()
        };
        (of(&self.repo), of(&self.worktree))
    }
}

fn question(id: &str, session: &str) -> Value {
    json!({ "id": id, "sessionID": session, "title": "Question", "fields": [{ "key": "q", "type": "string" }] })
}

#[tokio::test]
async fn loaded_folders_of_the_project_list_their_requests() {
    let project = project("pending-native").await;
    let questions = vec![question("frm_child", "ses_child"), question("frm_mcp", "global")];
    let permission = json!({ "id": "per_1", "sessionID": "ses_wt", "action": "bash", "resources": ["ls"] });
    {
        let mut mock = project.daemon.lock().unwrap();
        mock.forms.insert(project.repo.clone(), questions.clone());
        mock.permissions.insert(project.worktree.clone(), vec![permission.clone()]);
        mock.forms.insert(project.foreign.clone(), vec![question("frm_other", "ses_other")]);
    }

    // The subagent's own session is what attaches its question to the parent.
    let (repo, worktree) = project.pending().await;
    assert_eq!((&repo["status"], &worktree["status"]), (&json!("ok"), &json!("ok")));
    assert_eq!(repo["locations"][0]["forms"], json!(questions));
    assert_eq!(worktree["locations"][0]["permissions"], json!([permission]));
    assert!(!project.daemon.lock().unwrap().listed.contains(&project.foreign));

    // Answered meanwhile: a covered folder no longer names it.
    project.daemon.lock().unwrap().permissions.clear();
    let (_, worktree) = project.pending().await;
    assert_eq!(worktree["status"], "ok");
    assert_eq!(worktree["locations"][0]["permissions"], json!([]));

    // A closed folder has nothing pending and is not asked, which would load it.
    {
        let mut mock = project.daemon.lock().unwrap();
        mock.loaded = vec![project.repo.clone()];
        mock.listed.clear();
    }
    let (_, worktree) = project.pending().await;
    assert_eq!(worktree["status"], "ok");
    assert_eq!(worktree["locations"][0]["forms"], json!([]));
    assert!(!project.daemon.lock().unwrap().listed.contains(&project.worktree));
}

#[tokio::test]
async fn a_slow_folder_leaves_a_partial_answer() {
    let project = project("pending-slow").await;
    {
        let mut mock = project.daemon.lock().unwrap();
        mock.forms.insert(project.repo.clone(), vec![question("frm_1", "ses_1")]);
        mock.slow = Some(project.worktree.clone());
    }
    let (repo, worktree) = project.pending().await;
    assert_eq!(repo["status"], "ok");
    assert_eq!(repo["locations"][0]["forms"][0]["id"], "frm_1");
    assert_eq!((&worktree["status"], &worktree["reason"]), (&json!("error"), &json!("unavailable")));
    assert!(worktree.get("locations").is_none());
}
