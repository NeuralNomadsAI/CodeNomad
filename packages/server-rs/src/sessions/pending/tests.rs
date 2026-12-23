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
    slow: Vec<String>,
    /// Folder whose permission list fails.
    failing: Option<String>,
    /// A folder whose lists answer for the second one.
    strayed: Option<(String, String)>,
    listed: Vec<String>,
}
type Daemon = Arc<Mutex<Mock>>;

/// A project behind the handler of the route: its repository, then four worktrees.
struct Project {
    app: Shared,
    id: uuid::Uuid,
    folders: Vec<String>,
    foreign: String,
    daemon: Daemon,
}

async fn list(
    State(daemon): State<Daemon>,
    Query(query): Query<HashMap<String, String>>,
    forms: bool,
) -> Result<Json<Value>, Status> {
    let directory = query["location[directory]"].clone();
    let slow = {
        let mut mock = daemon.lock().unwrap();
        mock.listed.push(directory.clone());
        mock.slow.contains(&directory)
    };
    if slow {
        std::future::pending::<()>().await;
    }
    let mock = daemon.lock().unwrap();
    if !forms && mock.failing.as_ref() == Some(&directory) {
        return Err(Status::INTERNAL_SERVER_ERROR);
    }
    let rows = if forms { &mock.forms } else { &mock.permissions };
    let data = rows.get(&directory).cloned().unwrap_or_default();
    let answered = match &mock.strayed {
        Some((asked, other)) if *asked == directory => other.clone(),
        _ => directory,
    };
    Ok(Json(json!({ "location": { "directory": answered }, "data": data })))
}

async fn project(name: &str) -> Project {
    let base = crate::shared::test_dir(name);
    let repository = base.join("repo");
    std::fs::create_dir_all(&repository).unwrap();
    for args in [
        &["init", "--quiet"][..],
        &["config", "user.email", "test@example.com"],
        &["config", "user.name", "Test"],
        &["commit", "--allow-empty", "-m", "init"],
    ] {
        assert_eq!(crate::git::run(&repository, args, 4096).await.unwrap().code, 0);
    }
    let mut checkouts = vec![repository.clone()];
    for branch in ["wt1", "wt2", "wt3", "wt4"] {
        let path = base.join(branch);
        let args = ["worktree", "add", "--quiet", path.to_str().unwrap(), "-b", branch];
        assert_eq!(crate::git::run(&repository, &args, 4096).await.unwrap().code, 0);
        checkouts.push(path);
    }
    let text = |path: &Path| crate::fs_util::paths::canonicalize(path).unwrap().to_string_lossy().into_owned();
    let folders: Vec<String> = checkouts.iter().map(|path| text(path)).collect();
    let (repo, foreign) = (folders[0].clone(), text(&crate::shared::test_dir("pending-foreign")));
    let daemon = Daemon::default();
    daemon.lock().unwrap().loaded = folders.iter().chain([&foreign]).cloned().collect();

    let located = repo.clone();
    let trees: Vec<Value> = folders.iter().map(|directory| json!({ "directory": directory })).collect();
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
    Project { app, id, folders, foreign, daemon }
}

impl Project {
    /// The answer for every checkout, in the order of `folders`.
    async fn pending(&self) -> Vec<Value> {
        let pairs: Vec<_> = self.folders.iter().map(|folder| ("directories", folder)).collect();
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
        let of = |folder: &String| {
            body["directories"].as_array().unwrap().iter().find(|d| d["directory"] == folder.as_str()).unwrap().clone()
        };
        self.folders.iter().map(of).collect()
    }
}

fn question(id: &str, session: &str) -> Value {
    json!({ "id": id, "sessionID": session, "title": "Question", "fields": [{ "key": "q", "type": "string" }] })
}

fn assert_uncovered(answer: &Value) {
    assert_eq!((&answer["status"], &answer["reason"]), (&json!("error"), &json!("unavailable")), "{answer}");
    assert!(answer.get("locations").is_none(), "{answer}");
}

#[tokio::test]
async fn loaded_folders_of_the_project_list_their_requests() {
    let project = project("pending-native").await;
    let (repo, worktree) = (project.folders[0].clone(), project.folders[1].clone());
    let questions = vec![question("frm_child", "ses_child"), question("frm_mcp", "global")];
    let permission = json!({ "id": "per_1", "sessionID": "ses_wt", "action": "bash", "resources": ["ls"] });
    {
        let mut mock = project.daemon.lock().unwrap();
        mock.forms.insert(repo.clone(), questions.clone());
        mock.permissions.insert(worktree.clone(), vec![permission.clone()]);
        mock.forms.insert(project.foreign.clone(), vec![question("frm_other", "ses_other")]);
    }

    // The subagent's own session is what attaches its question to the parent.
    let answers = project.pending().await;
    assert!(answers.iter().all(|answer| answer["status"] == "ok"), "{answers:?}");
    assert_eq!(answers[0]["locations"][0]["forms"], json!(questions));
    assert_eq!(answers[1]["locations"][0]["permissions"], json!([permission]));
    assert!(!project.daemon.lock().unwrap().listed.contains(&project.foreign));

    // Answered meanwhile: a covered folder no longer names it.
    project.daemon.lock().unwrap().permissions.clear();
    let answers = project.pending().await;
    assert_eq!(answers[1]["status"], "ok");
    assert_eq!(answers[1]["locations"][0]["permissions"], json!([]));

    // A closed folder has nothing pending and is not asked, which would load it.
    {
        let mut mock = project.daemon.lock().unwrap();
        mock.loaded = vec![repo];
        mock.listed.clear();
    }
    let answers = project.pending().await;
    assert_eq!(answers[1]["status"], "ok");
    assert_eq!(answers[1]["locations"][0]["forms"], json!([]));
    assert!(!project.daemon.lock().unwrap().listed.contains(&worktree));
}

#[tokio::test]
async fn an_unproven_list_leaves_its_folder_uncovered() {
    let project = project("pending-unproven").await;
    {
        let mut mock = project.daemon.lock().unwrap();
        // Its questions answer, its permissions do not.
        mock.forms.insert(project.folders[0].clone(), vec![question("frm_1", "ses_1")]);
        mock.failing = Some(project.folders[0].clone());
        mock.strayed = Some((project.folders[1].clone(), project.foreign.clone()));
    }
    let answers = project.pending().await;
    assert_uncovered(&answers[0]);
    assert_uncovered(&answers[1]);
    assert_eq!(answers[2]["status"], "ok");
}

#[tokio::test]
async fn stalled_folders_do_not_keep_the_others_waiting() {
    let project = project("pending-slow").await;
    {
        let mut mock = project.daemon.lock().unwrap();
        // Four stalled folders are read before the healthy one.
        mock.slow = project.folders[..4].to_vec();
        mock.forms.insert(project.folders[4].clone(), vec![question("frm_1", "ses_1")]);
    }
    let answers = project.pending().await;
    answers[..4].iter().for_each(assert_uncovered);
    assert_eq!(answers[4]["locations"][0]["forms"][0]["id"], "frm_1");
}
