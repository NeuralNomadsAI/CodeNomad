use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::StatusCode as Status,
    response::{IntoResponse, Response},
    routing::get,
};
use codenomad_missions::{
    Execution, NewMission, Profiles, Rule, RuleKind, Status as MissionStatus, Store, Trigger, When, session_id,
};
use serde_json::{Value, json};

use super::{
    FILE, Record,
    project_scope::{ProjectScope, canonical_key},
    rpc,
};
use crate::{
    App, Shared, Workspace, auth, missions::v3_rpc::OpenedWorkspace, opencode::Native, shared::panic_guard::Lock,
};

struct SessionFake {
    sessions: Mutex<HashMap<String, Value>>,
}

async fn fake_session(State(fake): State<Arc<SessionFake>>, AxumPath(id): AxumPath<String>) -> Response {
    match fake.sessions.lock().unwrap().get(&id).cloned() {
        Some(record) => Json(json!({ "data": record })).into_response(),
        None => (Status::NOT_FOUND, Json(json!({ "error": "not found" }))).into_response(),
    }
}

struct TestEnv {
    root: PathBuf,
    app: Shared,
    fake: Arc<SessionFake>,
    record: Record,
    endpoint: Arc<crate::opencode::Endpoint>,
}

impl TestEnv {
    async fn new(name: &str) -> Self {
        let root = crate::shared::test_dir(name);
        let root = crate::fs_util::paths::canonicalize(&root).unwrap_or(root);
        let fake = Arc::new(SessionFake { sessions: Mutex::new(HashMap::new()) });
        let router = Router::new().route("/api/session/{id}", get(fake_session)).with_state(fake.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let native = Native::test_connection(addr);
        let endpoint = native.endpoint().unwrap();
        let record = Arc::new(Lock::new(Store::open(&root.join(FILE)).unwrap()));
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
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            root.join("config.yaml").to_str().unwrap(),
        ));
        let mut app = App::new(
            auth,
            0,
            root.clone(),
            root.clone(),
            false,
            settings,
            Value::Null,
            native,
            Default::default(),
            None,
            crate::files::watch::Watches::new(tokio::sync::mpsc::channel(1).0),
        );
        app.mission_reads = true;
        let app = Arc::new(app);
        assert!(app.missions.set(record.clone()).is_ok());
        Self { root, app, fake, record, endpoint }
    }

    fn open(&self, dir: &Path, project: &str) -> OpenedWorkspace {
        let dir_str = dir.to_str().unwrap().to_owned();
        let workspace = Workspace {
            id: uuid::Uuid::new_v4(),
            request_id: None,
            location: json!({ "directory": dir_str }),
            path: dir.to_path_buf(),
            name: None,
            status: "running",
            proxy_path: String::new(),
            binary_id: Default::default(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            temporary: None,
        };
        OpenedWorkspace {
            workspace,
            dir: dir_str.clone(),
            project: project.to_owned(),
            canonical: dir_str,
            endpoint: self.endpoint.clone(),
            initial: String::new(),
            display: Arc::new(AtomicBool::new(true)),
        }
    }

    async fn rpc(&self, opened: &OpenedWorkspace, method: &str, input: Value) -> Result<Value, crate::Error> {
        rpc::call(&self.app, &self.record, opened, &[], method, input).await
    }

    fn seed(&self, project: &str, dir: &Path, title: &str, parent: Option<String>, calendar: Vec<Rule>) -> String {
        self.record
            .lock()
            .unwrap()
            .create(
                &NewMission {
                    project: project.to_owned(),
                    parent,
                    title: title.to_owned(),
                    objective: format!("Objective {title}"),
                    playbook: "custom".into(),
                    directory: dir.to_str().unwrap().to_owned(),
                    calendar,
                    ..Default::default()
                },
                10,
            )
            .unwrap()
            .id
    }
}

fn make_git_repo(dir: &Path) -> PathBuf {
    let common = dir.join(".git");
    std::fs::create_dir_all(common.join("objects")).unwrap();
    std::fs::create_dir_all(common.join("refs/heads")).unwrap();
    std::fs::write(common.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    common
}

fn make_linked_worktree(main_common: &Path, name: &str, wt_dir: &Path) {
    let admin = main_common.join("worktrees").join(name);
    std::fs::create_dir_all(&admin).unwrap();
    std::fs::create_dir_all(wt_dir).unwrap();
    let git_file = wt_dir.join(".git");
    std::fs::write(&git_file, format!("gitdir: {}\n", admin.display())).unwrap();
    std::fs::write(admin.join("gitdir"), format!("{}\n", git_file.display())).unwrap();
    std::fs::write(admin.join("commondir"), "../..\n").unwrap();
    std::fs::write(admin.join("HEAD"), "ref: refs/heads/feature\n").unwrap();
}

fn make_submodule(parent_common: &Path, name: &str, sub_dir: &Path) {
    let module_git = parent_common.join("modules").join(name);
    std::fs::create_dir_all(module_git.join("objects")).unwrap();
    std::fs::create_dir_all(module_git.join("refs/heads")).unwrap();
    std::fs::write(module_git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::create_dir_all(sub_dir).unwrap();
    std::fs::write(sub_dir.join(".git"), format!("gitdir: {}\n", module_git.display())).unwrap();
}

fn hourly_rule() -> Rule {
    Rule {
        id: "r_hourly".into(),
        name: "Hourly".into(),
        kind: RuleKind::Mission,
        enabled: true,
        trigger: When::Every { every: "1 hour".into(), tz: None },
        prompt: None,
        conditions: vec![],
    }
}

fn manual() -> Trigger {
    Trigger { kind: "manual".into(), cause: None }
}

fn ids(value: &Value, key: &str) -> Vec<String> {
    value[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().or_else(|| row["mission"]["id"].as_str()).unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn reattaches_old_project_id_preserving_running_state_and_rolls_back() {
    let env = TestEnv::new("missions-scope-reattach").await;
    let repo = env.root.join("repo");
    make_git_repo(&repo);
    let gone_wt = repo.join(".codenomad/worktrees/deleted-child");

    let root_id = env.seed("old_267", &repo, "Root", None, vec![hourly_rule()]);
    env.record.lock().unwrap().open_pass(&root_id, &manual(), 20).unwrap().unwrap();
    let child_id = env.seed("old_267", &gone_wt, "Child", Some(root_id.clone()), vec![]);
    let root_before = env.record.lock().unwrap().mission(&root_id).unwrap();
    let pass_before = env.record.lock().unwrap().current_pass(&root_id).unwrap().unwrap();
    let cal_before = env.record.lock().unwrap().calendar(&root_id).unwrap();
    assert_eq!(root_before.status, MissionStatus::Running);

    // Upgrade from OpenCode 2.6.7 to 2.7.0 project ID.
    let opened_270 = env.open(&repo, "new_270");
    let summaries = env.rpc(&opened_270, "summaries", json!({})).await.unwrap();
    assert_eq!(ids(&summaries, "missions").len(), 2);
    assert!(summaries["missions"].as_array().unwrap().iter().all(|doc| opened_270.owns_doc(doc)));

    let list = env.rpc(&opened_270, "list", json!({})).await.unwrap();
    assert_eq!(ids(&list, "missions").len(), 2);
    let calendars = env.rpc(&opened_270, "inventory", json!({ "view": "calendars" })).await.unwrap();
    assert_eq!(ids(&calendars, "missions"), vec![root_id.clone()]);

    let got = env.rpc(&opened_270, "get", json!({ "missionID": root_id })).await.unwrap();
    assert!(opened_270.owns_doc(&got["mission"]));
    let root_after = env.record.lock().unwrap().mission(&root_id).unwrap();
    assert_eq!(root_after.project, "new_270");
    assert_eq!(root_after.revision, root_before.revision);
    assert_eq!(root_after.updated, root_before.updated);
    assert_eq!(env.record.lock().unwrap().mission(&child_id).unwrap().project, "new_270");
    assert_eq!(env.record.lock().unwrap().current_pass(&root_id).unwrap().unwrap().id, pass_before.id);
    assert_eq!(env.record.lock().unwrap().calendar(&root_id).unwrap(), cal_before);

    let updated = env.rpc(&opened_270, "update", json!({ "missionID": root_id, "title": "Renamed" })).await.unwrap();
    assert_eq!(updated["title"], "Renamed");

    // A Mission created under 2.7.0 follows rollback to 2.6.7 as well.
    let fresh_id = env.seed("new_270", &repo, "Fresh", None, vec![]);
    let opened_267 = env.open(&repo, "old_267");
    let rolled = env.rpc(&opened_267, "summaries", json!({})).await.unwrap();
    let rolled_ids = ids(&rolled, "missions");
    assert!(rolled_ids.contains(&root_id) && rolled_ids.contains(&child_id) && rolled_ids.contains(&fresh_id));
    assert!(rolled["missions"].as_array().unwrap().iter().all(|doc| opened_267.owns_doc(doc)));
    for id in [&root_id, &child_id, &fresh_id] {
        assert_eq!(env.record.lock().unwrap().mission(id).unwrap().project, "old_267");
    }
}

#[tokio::test]
async fn isolates_two_clones_sharing_the_same_remote_project_id() {
    let env = TestEnv::new("missions-scope-clones").await;
    let clone_a = env.root.join("clone-a");
    let clone_b = env.root.join("clone-b");
    make_git_repo(&clone_a);
    make_git_repo(&clone_b);

    let a_id = env.seed("shared_270", &clone_a, "A", None, vec![hourly_rule()]);
    let b_id = env.seed("shared_270", &clone_b, "B", None, vec![hourly_rule()]);
    env.fake.sessions.lock().unwrap().insert(
        "ses_clone_b".into(),
        json!({
            "id": "ses_clone_b",
            "projectID": "shared_270",
            "location": { "directory": clone_b },
        }),
    );

    let opened_a = env.open(&clone_a, "shared_270");
    assert_eq!(ids(&env.rpc(&opened_a, "summaries", json!({})).await.unwrap(), "missions"), vec![a_id.clone()]);
    assert_eq!(ids(&env.rpc(&opened_a, "list", json!({})).await.unwrap(), "missions"), vec![a_id.clone()]);
    assert_eq!(
        ids(&env.rpc(&opened_a, "inventory", json!({ "view": "calendars" })).await.unwrap(), "missions"),
        vec![a_id.clone()]
    );
    assert_eq!(env.rpc(&opened_a, "get", json!({ "missionID": b_id })).await.unwrap_err().0, Status::NOT_FOUND);
    assert_eq!(
        env.rpc(&opened_a, "update", json!({ "missionID": b_id, "title": "Steal" })).await.unwrap_err().0,
        Status::NOT_FOUND
    );
    let (status, Json(body)) =
        env.rpc(&opened_a, "create", json!({ "title": "Sub", "objective": "O", "parentID": b_id })).await.unwrap_err();
    assert_eq!(status, Status::CONFLICT, "{body}");
    assert!(body["error"].as_str().unwrap_or_default().contains("parent"), "{body}");
    let (status, Json(body)) =
        env.rpc(&opened_a, "update", json!({ "missionID": a_id, "parentID": b_id })).await.unwrap_err();
    assert_eq!(status, Status::CONFLICT, "{body}");
    assert!(body["error"].as_str().unwrap_or_default().contains("parent"), "{body}");
    let (status, Json(body)) = env
        .rpc(&opened_a, "create", json!({ "title": "S", "objective": "O", "sessionID": "ses_clone_b" }))
        .await
        .unwrap_err();
    assert_eq!(status, Status::BAD_REQUEST, "{body}");
    assert!(body["error"].as_str().unwrap_or_default().contains("another project"), "{body}");
}

#[test]
fn worktree_ownership_handles_live_deleted_replaced_and_sibling_checkouts() {
    let root = crate::shared::test_dir("missions-scope-worktrees");
    let root = crate::fs_util::paths::canonicalize(&root).unwrap_or(root);
    let main_repo = root.join("main");
    let sibling_clone = root.join("sibling");
    let main_common = make_git_repo(&main_repo);
    let sibling_common = make_git_repo(&sibling_clone);

    let live_internal = main_repo.join(".codenomad/worktrees/feat-live");
    let live_external = root.join("ext-wt");
    let gone_internal = main_repo.join(".codenomad/worktrees/feat-gone");
    let gone_external = root.join("ext-wt-gone");
    let replaced_external = root.join("ext-wt-replaced");
    let sibling_wt = root.join("sibling-wt");
    make_linked_worktree(&main_common, "feat-live", &live_internal);
    make_linked_worktree(&main_common, "ext-wt", &live_external);
    make_linked_worktree(&main_common, "ext-wt-gone", &gone_external);
    make_linked_worktree(&main_common, "ext-wt-replaced", &replaced_external);
    make_linked_worktree(&sibling_common, "sibling-wt", &sibling_wt);
    std::fs::remove_dir_all(&gone_external).unwrap();
    std::fs::remove_dir_all(&replaced_external).unwrap();
    make_git_repo(&replaced_external);

    let scope = ProjectScope::from_opened(main_repo.to_str().unwrap(), main_repo.to_str().unwrap());
    assert!(scope.owns_directory(live_internal.to_str().unwrap()));
    assert!(scope.owns_directory(live_external.to_str().unwrap()));
    assert!(scope.owns_directory(gone_internal.to_str().unwrap()));
    assert!(scope.owns_directory(gone_external.to_str().unwrap()));
    assert!(!scope.owns_directory(replaced_external.to_str().unwrap()));
    assert!(!scope.owns_directory(sibling_wt.to_str().unwrap()));
    let traversal = format!("{}/.codenomad/worktrees/../secret", main_repo.to_str().unwrap());
    assert!(!scope.owns_directory(&traversal));

    // Opening directly from a linked worktree still owns the main checkout and sibling worktrees.
    let wt_scope = ProjectScope::from_opened(live_external.to_str().unwrap(), live_external.to_str().unwrap());
    assert!(wt_scope.owns_directory(main_repo.to_str().unwrap()));
    assert!(wt_scope.owns_directory(live_internal.to_str().unwrap()));
    assert!(wt_scope.owns_directory(gone_internal.to_str().unwrap()));
    assert!(!wt_scope.owns_directory(sibling_wt.to_str().unwrap()));
}

#[tokio::test]
async fn handles_no_remote_changed_remote_and_global_non_git_projects() {
    let env = TestEnv::new("missions-scope-remote-global").await;
    let git_repo = env.root.join("no-remote");
    let plain_dir = env.root.join("plain");
    make_git_repo(&git_repo);
    std::fs::create_dir_all(&plain_dir).unwrap();

    // Git repo without remote or with changed remote URL.
    let git_id = env.seed("local_hash_1", &git_repo, "Local", None, vec![]);
    let opened_renamed = env.open(&git_repo, "remote_hash_2");
    assert_eq!(ids(&env.rpc(&opened_renamed, "summaries", json!({})).await.unwrap(), "missions"), vec![git_id.clone()]);
    assert_eq!(env.record.lock().unwrap().mission(&git_id).unwrap().project, "remote_hash_2");

    // Non-Git project switching between "global" and a folder hash.
    let plain_id = env.seed("global", &plain_dir, "Plain", None, vec![]);
    let opened_hashed = env.open(&plain_dir, "folder_hash");
    assert_eq!(
        ids(&env.rpc(&opened_hashed, "summaries", json!({})).await.unwrap(), "missions"),
        vec![plain_id.clone()]
    );
    assert_eq!(env.record.lock().unwrap().mission(&plain_id).unwrap().project, "folder_hash");
    let opened_global = env.open(&plain_dir, "global");
    assert_eq!(
        ids(&env.rpc(&opened_global, "summaries", json!({})).await.unwrap(), "missions"),
        vec![plain_id.clone()]
    );
    assert_eq!(env.record.lock().unwrap().mission(&plain_id).unwrap().project, "global");
}

#[test]
fn rejects_nested_repos_submodules_nested_non_git_and_moved_folders() {
    let root = crate::shared::test_dir("missions-scope-nested-moved");
    let root = crate::fs_util::paths::canonicalize(&root).unwrap_or(root);
    let parent = root.join("parent");
    let parent_common = make_git_repo(&parent);
    let plain_sub = parent.join("packages/app");
    std::fs::create_dir_all(&plain_sub).unwrap();
    let nested_repo = parent.join("nested-repo");
    make_git_repo(&nested_repo);
    let submodule = parent.join("vendor/sub");
    make_submodule(&parent_common, "sub", &submodule);

    let mut git_scope = ProjectScope::from_opened(parent.to_str().unwrap(), parent.to_str().unwrap());
    assert!(git_scope.owns_directory(plain_sub.to_str().unwrap()));
    assert!(!git_scope.owns_directory(nested_repo.to_str().unwrap()));
    assert!(!git_scope.owns_directory(submodule.to_str().unwrap()));
    assert!(!git_scope.owns_directory(r"\\foreign-server\share\repo"));
    assert!(!git_scope.owns_directory("//foreign-server/share/repo"));
    git_scope.precheck(&[plain_sub.to_str().unwrap().into(), nested_repo.to_str().unwrap().into()]);
    assert!(git_scope.owns_prechecked(plain_sub.to_str().unwrap()));
    assert!(!git_scope.owns_prechecked(nested_repo.to_str().unwrap()));

    let plain_parent = root.join("plain-parent");
    let plain_child = plain_parent.join("child");
    std::fs::create_dir_all(&plain_child).unwrap();
    let plain_scope = ProjectScope::from_opened(plain_parent.to_str().unwrap(), plain_parent.to_str().unwrap());
    assert!(plain_scope.owns_directory(plain_parent.to_str().unwrap()));
    assert!(!plain_scope.owns_directory(plain_child.to_str().unwrap()));

    let moved_new = root.join("moved-new");
    let moved_old = root.join("moved-old");
    make_git_repo(&moved_new);
    let moved_scope = ProjectScope::from_opened(moved_new.to_str().unwrap(), moved_new.to_str().unwrap());
    assert!(!moved_scope.owns_directory(moved_old.to_str().unwrap()));
}

#[tokio::test]
async fn normalizes_windows_case_separators_drive_root_and_verbatim_prefixes() {
    assert_eq!(canonical_key(r"D:\CodeNomad"), "d:/codenomad");
    assert_eq!(canonical_key("d:/codenomad/"), "d:/codenomad");
    assert_eq!(canonical_key(r"D:\CODENOMAD\"), "d:/codenomad");
    assert_eq!(canonical_key(r"D:\\CodeNomad\\"), "d:/codenomad");
    assert_eq!(canonical_key(r"\\?\D:\CodeNomad"), "d:/codenomad");
    assert_eq!(canonical_key("//?/D:/CodeNomad/"), "d:/codenomad");
    assert_eq!(canonical_key(r"D:\"), "d:/");
    assert_eq!(canonical_key("d:/"), "d:/");
    assert_eq!(canonical_key(r"\\?\D:\"), "d:/");
    assert_eq!(canonical_key("//?/D:"), "d:/");
    assert_eq!(canonical_key(r"\\?\UNC\Server\Share\Repo\"), "//server/share/repo");
    assert_eq!(canonical_key(r"\\server\share\repo\"), "//server/share/repo");
    assert_eq!(canonical_key(""), "");
    assert_eq!(canonical_key("   "), "");

    let env = TestEnv::new("missions-scope-variants").await;
    let repo = env.root.join("CaseRepo");
    make_git_repo(&repo);
    let repo_str = repo.to_str().unwrap();
    let stored_dir = if cfg!(windows) { repo_str.replace('\\', "/").to_uppercase() } else { format!("{repo_str}///") };
    let mission_id = env
        .record
        .lock()
        .unwrap()
        .create(
            &NewMission {
                project: "old_id".into(),
                title: "Variant".into(),
                directory: stored_dir,
                ..Default::default()
            },
            10,
        )
        .unwrap()
        .id;
    let opened = env.open(&repo, "new_id");
    assert_eq!(ids(&env.rpc(&opened, "summaries", json!({})).await.unwrap(), "missions"), vec![mission_id.clone()]);
    assert_eq!(env.record.lock().unwrap().mission(&mission_id).unwrap().project, "new_id");
}

#[tokio::test]
async fn legacy_unknown_or_empty_playbook_allows_rename_and_calendar_edit_while_rejecting_invalid_template() {
    let env = TestEnv::new("missions-scope-legacy-playbook").await;
    let clone_a = env.root.join("clone-a");
    let clone_b = env.root.join("clone-b");
    make_git_repo(&clone_a);
    make_git_repo(&clone_b);

    let legacy_profiles = Profiles {
        coordinator: Execution { agent: Some("coord".into()), ..Default::default() },
        roles: [("removed_role".into(), Execution { agent: Some("old".into()), ..Default::default() })].into(),
    };
    let legacy_id = env
        .record
        .lock()
        .unwrap()
        .create(
            &NewMission {
                project: "shared_270".into(),
                title: "Legacy".into(),
                objective: "Obj".into(),
                playbook: "removed_playbook".into(),
                profiles: legacy_profiles.clone(),
                directory: clone_a.to_str().unwrap().to_owned(),
                ..Default::default()
            },
            10,
        )
        .unwrap()
        .id;

    let choices_legacy_id = env
        .record
        .lock()
        .unwrap()
        .create(
            &NewMission {
                project: "shared_270".into(),
                title: "Choices Legacy".into(),
                objective: "Obj".into(),
                playbook: "removed_playbook".into(),
                profiles: legacy_profiles.clone(),
                directory: clone_a.to_str().unwrap().to_owned(),
                ..Default::default()
            },
            11,
        )
        .unwrap()
        .id;
    let empty_id = env
        .record
        .lock()
        .unwrap()
        .create(
            &NewMission {
                project: "shared_270".into(),
                title: "Empty".into(),
                objective: "Obj".into(),
                playbook: String::new(),
                directory: clone_a.to_str().unwrap().to_owned(),
                ..Default::default()
            },
            11,
        )
        .unwrap()
        .id;
    let other_clone_id = env.seed("shared_270", &clone_b, "Other", None, vec![]);
    let opened_a = env.open(&clone_a, "shared_270");

    let renamed = env.rpc(&opened_a, "update", json!({ "missionID": legacy_id, "title": "Renamed" })).await.unwrap();
    assert_eq!(renamed["title"], "Renamed");
    assert_eq!(env.record.lock().unwrap().mission(&legacy_id).unwrap().playbook, "removed_playbook");

    env.rpc(
        &opened_a,
        "update",
        json!({ "missionID": legacy_id, "schedules": [hourly_rule()], "scheduleEnabled": false }),
    )
    .await
    .unwrap();
    let suspended = env.record.lock().unwrap().mission(&legacy_id).unwrap();
    assert_eq!(suspended.playbook, "removed_playbook");
    assert_eq!(suspended.status, MissionStatus::Paused);

    let session = {
        let mut store = env.record.lock().unwrap();
        let pass = store.open_pass(&legacy_id, &manual(), 12).unwrap().unwrap().id;
        let session = session_id(&pass);
        store.give_session(&pass, &session).unwrap();
        session
    };
    assert_eq!(env.record.lock().unwrap().mission(&legacy_id).unwrap().status, MissionStatus::Running);
    env.fake.sessions.lock().unwrap().insert(session.clone(), json!({ "id": session, "agent": "coord" }));

    let unchanged_profiles = serde_json::to_value(&legacy_profiles).unwrap();
    env.rpc(
        &opened_a,
        "update",
        json!({
            "missionID": legacy_id,
            "title": "Renamed again",
            "profiles": unchanged_profiles,
            "preserveUnchangedProfiles": true,
        }),
    )
    .await
    .unwrap();
    let kept = env.record.lock().unwrap().mission(&legacy_id).unwrap();
    assert_eq!(kept.playbook, "removed_playbook");
    assert!(kept.profiles.roles.contains_key("removed_role"));

    let (status, Json(body)) = env
        .rpc(
            &opened_a,
            "update",
            json!({
                "missionID": legacy_id,
                "profiles": unchanged_profiles,
                "preserveUnchangedProfiles": true,
                "expectedCoordinator": { "agent": "drifted" },
            }),
        )
        .await
        .unwrap_err();
    assert_eq!((status, body["code"].as_str()), (Status::CONFLICT, Some("session-selection-stale")), "{body}");

    env.rpc(
        &opened_a,
        "update",
        json!({
            "missionID": legacy_id,
            "profiles": unchanged_profiles,
            "preserveUnchangedProfiles": true,
            "expectedCoordinator": { "agent": "coord" },
        }),
    )
    .await
    .unwrap();
    let kept = env.record.lock().unwrap().mission(&legacy_id).unwrap();
    assert_eq!(kept.playbook, "removed_playbook");
    assert!(kept.profiles.roles.contains_key("removed_role"));

    let (status, Json(body)) = env
        .rpc(
            &opened_a,
            "update",
            json!({
                "missionID": legacy_id,
                "profiles": {
                    "coordinator": { "agent": "plan" },
                    "roles": { "removed_role": { "agent": "old" } },
                },
                "preserveUnchangedProfiles": true,
                "expectedCoordinator": { "agent": "drifted" },
            }),
        )
        .await
        .unwrap_err();
    assert_eq!((status, body["code"].as_str()), (Status::CONFLICT, Some("session-selection-stale")), "{body}");

    let (status, Json(body)) =
        env.rpc(&opened_a, "update", json!({ "missionID": legacy_id, "parentID": other_clone_id })).await.unwrap_err();
    assert_eq!(status, Status::CONFLICT, "{body}");
    assert!(body["error"].as_str().unwrap_or_default().contains("parent"), "{body}");

    for bad in ["nonexistent", "", "removed_playbook"] {
        let (status, Json(body)) =
            env.rpc(&opened_a, "update", json!({ "missionID": legacy_id, "template": bad })).await.unwrap_err();
        assert_eq!(status, Status::BAD_REQUEST, "{bad}: {body}");
        assert!(body["error"].as_str().unwrap_or_default().contains("Playbook"), "{bad}: {body}");
    }

    env.rpc(
        &opened_a,
        "update",
        json!({
            "missionID": legacy_id,
            "profiles": { "coordinator": { "agent": "build" } },
            "partialProfiles": true,
        }),
    )
    .await
    .unwrap();
    let coord_updated = env.record.lock().unwrap().mission(&legacy_id).unwrap();
    assert_eq!(coord_updated.playbook, "removed_playbook");
    assert_eq!(coord_updated.profiles.coordinator.agent.as_deref(), Some("build"));
    assert_eq!(coord_updated.profiles.roles.get("removed_role").and_then(|e| e.agent.as_deref()), Some("old"));

    let (status, Json(body)) = env
        .rpc(
            &opened_a,
            "update",
            json!({
                "missionID": legacy_id,
                "profiles": { "roles": { "removed_role": { "agent": "x" } } },
                "partialProfiles": true,
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(status, Status::BAD_REQUEST, "{body}");

    env.rpc(
        &opened_a,
        "update",
        json!({
            "missionID": legacy_id,
            "profiles": { "roles": { "specialist": { "agent": "spec" } } },
            "partialProfiles": true,
        }),
    )
    .await
    .unwrap();
    let migrated = env.record.lock().unwrap().mission(&legacy_id).unwrap();
    assert_eq!(migrated.playbook, "custom");
    assert_eq!(migrated.profiles.roles.get("specialist").and_then(|e| e.agent.as_deref()), Some("spec"));
    assert!(!migrated.profiles.roles.contains_key("removed_role"));

    env.rpc(&opened_a, "update", json!({ "missionID": choices_legacy_id, "profileChoices": {} })).await.unwrap();
    let choices_migrated = env.record.lock().unwrap().mission(&choices_legacy_id).unwrap();
    assert_eq!(choices_migrated.playbook, "custom");
    assert!(!choices_migrated.profiles.roles.contains_key("removed_role"));

    env.rpc(&opened_a, "update", json!({ "missionID": empty_id, "title": "Empty renamed" })).await.unwrap();
    assert_eq!(env.record.lock().unwrap().mission(&empty_id).unwrap().playbook, "");
    env.rpc(
        &opened_a,
        "update",
        json!({
            "missionID": empty_id,
            "profiles": { "coordinator": { "agent": "build" } },
            "partialProfiles": true,
        }),
    )
    .await
    .unwrap();
    let updated_empty = env.record.lock().unwrap().mission(&empty_id).unwrap();
    assert_eq!(updated_empty.playbook, "custom");
    assert_eq!(updated_empty.profiles.coordinator.agent.as_deref(), Some("build"));
}
