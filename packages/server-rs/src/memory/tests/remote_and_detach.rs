use super::super::model::{self, Code};
use super::super::store::{Mutation, Namespace, Store};
use super::super::{identity, lock, routes, service, yaml};
use super::{entry, memory_app, open_memory_project, temp, wait_for_memory_lock_candidate};
use serde_json::{Value, json};
use std::{fs, path::Path};

#[tokio::test]
async fn remote_memory_settings_refuses_reads_and_writes_if_opt_in_is_revoked_while_waiting() {
    let base = temp("remote-memory-opt-in-revocation");
    let app = memory_app(&base, crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into()));
    let configure = |value| {
        assert!(
            app.settings
                .patch(crate::settings::Kind::Config, "ui", &json!({"settings":{"multiBackend":value}}))
                .is_ok()
        );
    };
    for read in [true, false] {
        configure(true);
        let lock = super::super::lock::acquire(&base.join("memory"), None).await.unwrap();
        let task_app = app.clone();
        let update = tokio::spawn(async move {
            if read {
                service::enabled_for_ui(&task_app, true, &tokio_util::sync::CancellationToken::new()).await
            } else {
                service::set_enabled(&task_app, false, true, None).await
            }
        });
        wait_for_memory_lock_candidate(&base).await;
        configure(false);
        lock.release().await.unwrap();
        assert_eq!(update.await.unwrap().unwrap_err().code.status(), 403);
        assert!(service::enabled(&app).unwrap());
    }
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn remote_memory_settings_disconnect_cleans_up_its_queued_lock() {
    let base = temp("remote-memory-settings-disconnect");
    let app = memory_app(&base, crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into()));
    assert!(
        app.settings.patch(crate::settings::Kind::Config, "ui", &json!({"settings":{"multiBackend":true}})).is_ok()
    );
    let lock = super::super::lock::acquire(&base.join("memory"), None).await.unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();
    let handler = tokio::spawn(routes::settings(
        axum::extract::State(app),
        axum::Extension(crate::auth::Principal(cancel.clone())),
        None,
        Some(axum::Extension(crate::auth::remote::MemoryOptInRequired)),
        axum::http::Method::GET,
        axum::http::HeaderMap::new(),
        axum::body::Bytes::new(),
    ));
    wait_for_memory_lock_candidate(&base).await;
    handler.abort();
    let _ = handler.await;
    cancel.cancel();
    lock.release().await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while fs::read_dir(&base)
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().starts_with("memory.lock"))
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("disconnect must leave no repository lock or candidate");
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn remote_memory_post_refuses_queued_reads_and_writes_when_opt_in_is_revoked() {
    let base = temp("remote-memory-post-opt-in");
    let app = memory_app(&base, crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into()));
    let configure = |value| {
        assert!(
            app.settings
                .patch(crate::settings::Kind::Config, "ui", &json!({"settings":{"multiBackend":value}}))
                .is_ok()
        );
    };
    let directory = base.join("memory");
    let file = directory.join("global/note-1.md");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let saved = entry("note-1", "Note", "Fixture text");
    let text = yaml::encode_entry(&saved).unwrap();
    fs::write(&file, &text).unwrap();
    for operation in [
        json!({"action":"list","scope":"global"}),
        json!({"action":"delete","scope":"global","id":"note-1","revision":model::revision(&saved)}),
    ] {
        configure(true);
        let lock = super::super::lock::acquire(&directory, None).await.unwrap();
        let task_app = app.clone();
        let request = tokio::spawn(async move { service::execute_ui(&task_app, &operation, None, true, None).await });
        wait_for_memory_lock_candidate(&base).await;
        configure(false);
        lock.release().await.unwrap();
        assert_eq!(request.await.unwrap().unwrap_err().code, Code::Disabled);
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
        assert!(!directory.join(".transaction.json").exists());
    }
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn project_save_acknowledges_the_commit_and_retries_without_another_commit() {
    use axum::{Json, Router, http::StatusCode, routing::get};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let _git = crate::git::test_git_serial().await;
    let base = temp("save-confirmation");
    let project = dunce::canonicalize(&base).unwrap().join("project");
    fs::create_dir(&project).unwrap();
    let project_id = identity::resolve(project.to_str().unwrap()).await.unwrap();
    let head = base.join("memory").join(".git").join("refs").join("heads").join("main");
    let fail_after_commit = Arc::new(AtomicBool::new(true));
    let upstream = {
        let directory = project.clone();
        let (head, fail_after_commit) = (head.clone(), fail_after_commit.clone());
        Router::new().route(
            "/api/session/ses_memory",
            get(move || {
                let unavailable = fail_after_commit.load(Ordering::Relaxed) && head.is_file();
                async move {
                    if unavailable {
                        return (StatusCode::SERVICE_UNAVAILABLE, Json(Value::Null));
                    }
                    (StatusCode::OK, Json(json!({"data":{"id":"ses_memory","location":{"directory":directory}}})))
                }
            }),
        )
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app = memory_app(&base, crate::opencode::Native::test_connection(listener.local_addr().unwrap()));
    let upstream = tokio::spawn(async { axum::serve(listener, upstream).await.unwrap() });
    open_memory_project(&app, project);

    let save = json!({"action":"save","scope":"project",
        "content":{"title":"Build","type":"fact","text":"Run npm test."}});
    let send = async |command: Value| {
        service::execute(&app, &command, service::Target::Session("ses_memory".into()), false, None).await
    };
    let result = send(save.clone()).await;
    let committed = fs::read_to_string(&head).expect("the project save reached the Git branch");
    let ack = result.expect("a committed save succeeds even when the native session becomes unavailable");

    // Even an identical retry still needs live ownership before it can return a receipt.
    assert_eq!(send(save.clone()).await.unwrap_err().code, Code::Unreadable);
    fail_after_commit.store(false, Ordering::Relaxed);
    assert_eq!(send(save.clone()).await.unwrap(), ack);
    assert_eq!(fs::read_to_string(&head).unwrap(), committed);

    let mut edit = save;
    edit["id"] = ack["id"].clone();
    edit["revision"] = ack["revision"].clone();
    edit["content"]["text"] = json!("Run cargo test.");
    let edited = send(edit.clone()).await.unwrap();
    let committed = fs::read_to_string(&head).unwrap();
    assert_eq!(send(edit.clone()).await.unwrap(), edited);
    assert_eq!(fs::read_to_string(&head).unwrap(), committed);
    edit["content"]["text"] = json!("Stale change");
    assert_eq!(send(edit.clone()).await.unwrap_err().code, Code::Conflict);

    // The working copy alone cannot prove that the requested change was committed.
    let path =
        base.join("memory").join("projects").join(project_id).join(format!("{}.md", edit["id"].as_str().unwrap()));
    let mut uncommitted = yaml::decode_entry(&fs::read_to_string(&path).unwrap()).unwrap();
    uncommitted.text = edit["content"]["text"].as_str().unwrap().to_owned();
    fs::write(path, yaml::encode_entry(&uncommitted).unwrap()).unwrap();
    assert_eq!(send(edit).await.unwrap_err().code, Code::Conflict);
    assert_eq!(fs::read_to_string(&head).unwrap(), committed);

    upstream.abort();
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn dropped_operation_handler_completes_git_transaction_without_orphan_lock() {
    let _git = crate::git::test_git_serial().await;
    let base = temp("detach-op");
    let native = crate::opencode::Native::connect("unused-memory-stub").unwrap();
    let app = memory_app(&base, native);
    let store = Store::new(&base);
    store
        .mutate(&Namespace::Global, None, |_| async {
            Ok(Mutation::Save(entry("note-1", "Original", "before disconnect"), ()))
        })
        .await
        .unwrap();
    let original = store.list(&Namespace::Global, None).await.unwrap().into_iter().next().unwrap();
    let rev = model::revision(&original);

    // Hold the memory repository lock so the HTTP handler reaches its detached `tokio::spawn`
    // task and queues behind the lock before we simulate client disconnect by aborting the handler.
    let held = lock::acquire(&store.directory, None).await.unwrap();
    let body = axum::body::Bytes::from(
        json!({
            "operation": {
                "action": "save",
                "scope": "global",
                "id": original.id,
                "revision": rev,
                "content": { "title": "Updated", "type": "fact", "text": "after disconnect" }
            }
        })
        .to_string(),
    );
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(axum::http::header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/json"));
    let principal = crate::auth::Principal(tokio_util::sync::CancellationToken::new());
    let handler = tokio::spawn(routes::operation(
        axum::extract::State(app.clone()),
        axum::Extension(principal),
        None,
        None,
        headers,
        body,
    ));

    // Wait until the detached task publishes its lock candidate, proving `tokio::spawn` started.
    wait_for_memory_lock_candidate(&base).await;

    // Abort the HTTP handler future (client disconnect) and release our lock.
    handler.abort();
    let _ = handler.await;
    held.release().await.unwrap();

    // The detached Git transaction must still finish cleanly with zero orphan locks/journals.
    let commit_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if let Ok(entries) = store.list(&Namespace::Global, None).await
            && entries.iter().any(|e| e.text == "after disconnect")
        {
            break;
        }
        assert!(std::time::Instant::now() < commit_deadline, "detached memory Git mutation never completed");
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_no_orphan_memory_locks(&base, &store.directory);
    let _ = fs::remove_dir_all(&base);
}

fn assert_no_orphan_memory_locks(base: &Path, memory_dir: &Path) {
    assert!(!base.join("memory.lock").exists(), "memory.lock must be released");
    assert!(!memory_dir.join(".transaction.json").exists(), ".transaction.json must be removed");
    let git_dir = memory_dir.join(".git");
    assert!(!git_dir.join("index.lock").exists(), "no orphan index.lock");
    assert!(!git_dir.join("refs").join("heads").join("main.lock").exists(), "no orphan refs/heads/main.lock");
    let orphan_index = fs::read_dir(&git_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .any(|e| e.file_name().to_str().is_some_and(|n| n.starts_with("memory-index-")));
    assert!(!orphan_index, "no orphan memory-index-* files");
}

#[tokio::test]
async fn timed_out_read_completes_journal_recovery_without_orphan_lock() {
    let _git = crate::git::test_git_serial().await;
    let base = temp("detach-recover");
    let store = Store::new(&base);
    store
        .mutate(&Namespace::Global, None, |_| async { Ok(Mutation::Save(entry("kept", "Kept", "k"), ())) })
        .await
        .unwrap();

    // Plant an uncommitted journal (simulating a crash right after journal publication).
    let pending = yaml::encode_entry(&entry("recovered", "Recovered", "after timeout")).unwrap();
    let journal = super::super::store::ordered_json(&[
        ("version", json!(1)),
        ("id", json!(uuid::Uuid::new_v4().to_string())),
        ("file", json!("global/recovered.md")),
        ("content", json!(pending)),
    ]);
    fs::write(store.directory.join(".transaction.json"), journal).unwrap();

    // Hold the repository lock, poll `store.list` under a timeout (like `routes::sync`'s 2 s budget)
    // until the detached `Store::locked` task queues behind the lock, then drop the caller future
    // by exiting the inner block before releasing the lock.
    let held = lock::acquire(&store.directory, None).await.unwrap();
    {
        let mut list_fut = std::pin::pin!(store.list(&Namespace::Global, None));
        let wait_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let step = tokio::time::timeout(std::time::Duration::from_millis(10), list_fut.as_mut()).await;
            assert!(step.is_err(), "store.list must stay blocked while lock is held");
            let waiting = fs::read_dir(&base)
                .unwrap()
                .filter_map(|e| e.ok())
                .any(|e| e.file_name().to_str().is_some_and(|n| n.starts_with("memory.lock.")));
            if waiting {
                break;
            }
            assert!(std::time::Instant::now() < wait_deadline, "detached read must queue for lock");
        }
    }
    held.release().await.unwrap();

    // The detached `Store::locked` task must finish journal recovery and Git commit cleanly.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if !store.directory.join(".transaction.json").exists() && !base.join("memory.lock").exists() {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "detached journal recovery never completed");
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_no_orphan_memory_locks(&base, &store.directory);
    let ids: Vec<String> = store.list(&Namespace::Global, None).await.unwrap().into_iter().map(|e| e.id).collect();
    assert_eq!(ids, ["kept", "recovered"]);
    let _ = fs::remove_dir_all(&base);
}
