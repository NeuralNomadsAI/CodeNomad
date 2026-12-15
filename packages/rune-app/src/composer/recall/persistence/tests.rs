use super::*;
use rune::{Env, Runtime};

#[test]
fn ba106_settled_recall_uses_the_original_project_even_after_leaving_it() {
    let mut s = crate::init();
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session_directory = Some("/original".into());
    s.composer.picker.bind(backend);
    let (jobs, worker) = bounded(1);
    let (_results, read) = bounded(1);
    s.prompt_history.persistence.pipe = Some((jobs, read));
    defer_until_receipt(&mut s, "msg_attempt", "/review changes");
    assert!(worker.is_empty());
    s.composer.picker = Default::default();
    settle_recall(&mut s, "msg_attempt");
    assert!(
        matches!(worker.try_recv(), Ok(Job::Append(backend, _, text))
        if backend.session_directory.as_deref() == Some("/original") && text == "/review changes")
    );
    settle_recall(&mut s, "msg_attempt");
    assert!(worker.is_empty());
}

#[test]
fn a_failed_put_keeps_local_changes_for_the_next_submission() {
    use crate::files::test_http::Http;
    use serde_json::json;

    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/fixture/linked checkout".into());
        let key = Project::Direct(
            backend.base.clone(),
            backend.session_directory.clone().unwrap(),
        );
        let models = json!({"build":{"providerId":"fixture","modelId":"model"}});
        let (idle, after_idle) = bounded(1);
        let exchange = tokio::spawn(async move {
            let get = http.accept().await;
            assert_eq!(
                get.header.lines().next().unwrap(),
                "GET /api/storage/instances/%2Ffixture%2Flinked%20checkout HTTP/1.1"
            );
            get.reply(
                200,
                json!({ "messageHistory":["old"], "agentModelSelections":models }),
            )
            .await;
            let first = http.accept().await;
            assert!(
                first
                    .header
                    .starts_with("PUT /api/storage/instances/%2Ffixture%2Flinked%20checkout ")
            );
            assert_eq!(
                first.body,
                json!({"messageHistory":["first","old"], "agentModelSelections":models})
            );
            first.reply(503, json!({})).await;
            http.quiet().await;
            idle.send(()).await.unwrap();
            let refresh = http.accept().await;
            assert!(refresh.header.starts_with("GET "));
            refresh
                .reply(
                    200,
                    json!({"messageHistory":["old"], "agentModelSelections":models}),
                )
                .await;
            let second = http.accept().await;
            assert!(
                second
                    .header
                    .starts_with("PUT /api/storage/instances/%2Ffixture%2Flinked%20checkout ")
            );
            assert_eq!(
                second.body,
                json!({"messageHistory":["second","first","old"], "agentModelSelections":models})
            );
            second.reply(204, json!({})).await;
        });
        let mut failed = FailedWrites::default();
        failed.append(&backend, key.clone(), "first".into()).await;
        assert_eq!(failed.pending.len(), 1);
        after_idle.recv().await.unwrap();
        failed.append(&backend, key, "second".into()).await;
        assert!(failed.pending.is_empty());
        exchange.await.unwrap();
    });
}

#[test]
fn reopened_history_is_older_than_local_attempts_and_scoped_to_its_project() {
    let mut s = crate::init();
    s.draft = TextEdit::new("retained draft");
    assert!(super::super::record(&mut s, "local".into(), false));
    let (jobs, _worker) = bounded(1);
    let (results, read) = bounded(2);
    s.prompt_history.persistence.pipe = Some((jobs, read));
    results
        .try_send((
            Project::Direct("different".into(), "project".into()),
            Some((vec!["foreign".into()], BTreeMap::new(), vec![])),
        ))
        .unwrap();
    results
        .try_send((
            Project::Unbound,
            Some((
                (0..100).map(|n| format!("stored {n}")).collect(),
                BTreeMap::new(),
                vec![],
            )),
        ))
        .unwrap();
    assert!(poll(&mut s));
    assert_eq!(s.prompt_history.count(&Project::Unbound), 100);
    let mut rt = Runtime::new(s, crate::view, (800.0, 600.0), Env::new(false, 1.0));
    rt.update(|s, tx| {
        assert!(super::super::step(s, true, true, tx));
        assert_eq!(s.draft.text, "retained draft");
        assert!(super::super::step(s, true, true, tx));
        assert_eq!(s.draft.text, "stored 0");
        super::super::restore(s);
        assert_eq!(s.draft.text, "retained draft");
    });
}

#[test]
fn loaded_deduplicates_and_caps_projects_with_lru_eviction() {
    let mut storage = Storage::default();
    let project = |i: usize| Project::Direct("http://127.0.0.1:9/".into(), format!("/ws-{i}"));

    // Deduplicates repeated marks for the same project without growing `loaded`.
    storage.mark_loaded(project(0));
    storage.mark_loaded(project(0));
    assert_eq!(storage.loaded.len(), 1);

    // Fill up to MAX_CACHED_PROJECTS (128) projects with agent models.
    for i in 0..MAX_CACHED_PROJECTS {
        let p = project(i);
        storage.mark_loaded(p.clone());
        storage
            .agent_models_slot(p)
            .insert("build".into(), ("prov".into(), format!("model-{i}")));
    }
    assert_eq!(storage.loaded.len(), MAX_CACHED_PROJECTS);
    assert_eq!(storage.agent_models.len(), MAX_CACHED_PROJECTS);

    // Touching project(0) via `touch_loaded` alone protects its order in both `loaded`
    // and `agent_models_order`, making project(1) the least recently used.
    assert!(storage.touch_loaded(&project(0)));

    // Adding project(128) via `agent_models_slot` evicts LRU project(1) from both
    // `agent_models` and `loaded` while retaining touched project(0).
    let newest = project(MAX_CACHED_PROJECTS);
    storage
        .agent_models_slot(newest.clone())
        .insert("build".into(), ("prov".into(), "model-newest".into()));
    assert_eq!(storage.agent_models.len(), MAX_CACHED_PROJECTS);
    assert_eq!(storage.loaded.len(), MAX_CACHED_PROJECTS - 1);
    assert!(!storage.loaded.contains(&project(1)));
    assert!(!storage.agent_models.contains_key(&project(1)));
    assert!(!storage.touch_loaded(&project(1)));
    assert!(storage.loaded.contains(&project(0)));
    assert!(storage.agent_models.contains_key(&project(0)));
    assert!(storage.agent_models.contains_key(&newest));

    // Marking `newest` loaded fills the freed slot, and adding one more project via
    // `mark_loaded` evicts the next LRU project(2) from both `loaded` and `agent_models`.
    storage.mark_loaded(newest.clone());
    assert_eq!(storage.loaded.len(), MAX_CACHED_PROJECTS);
    assert!(storage.loaded.contains(&newest));
    assert!(storage.loaded.contains(&project(2)));
    assert!(storage.agent_models.contains_key(&project(2)));

    let next = project(MAX_CACHED_PROJECTS + 1);
    storage.mark_loaded(next.clone());
    assert_eq!(storage.loaded.len(), MAX_CACHED_PROJECTS);
    assert!(!storage.loaded.contains(&project(2)));
    assert!(!storage.agent_models.contains_key(&project(2)));
    assert!(storage.loaded.contains(&project(0)));
    assert!(storage.agent_models.contains_key(&project(0)));
    assert!(storage.loaded.contains(&next));
}

#[test]
fn draft_review_refocusing_retries_a_failed_history_read() {
    let mut s = crate::init();
    s.phase = Phase::Ready;
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session_directory = Some("/repo".into());
    s.composer.picker.bind(backend);
    let (jobs, worker) = bounded(1);
    let (results, read) = bounded(1);
    s.prompt_history.persistence.pipe = Some((jobs, read));
    s.draft.focused = true;
    poll(&mut s);
    let Job::Read(_, project) = worker.try_recv().unwrap() else {
        panic!("expected initial read");
    };
    results.try_send((project, None)).unwrap();
    poll(&mut s);
    poll(&mut s);
    assert!(worker.is_empty());
    s.draft.focused = false;
    poll(&mut s);
    s.draft.focused = true;
    poll(&mut s);
    assert!(matches!(worker.try_recv(), Ok(Job::Read(..))));
}

#[test]
fn draft_review_retry_keeps_history_written_by_another_window() {
    use crate::files::test_http::Http;
    use serde_json::json;

    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo".into());
        let key = Project::Direct(backend.base.clone(), "/repo".into());
        let exchange = tokio::spawn(async move {
            let mut document = json!({"messageHistory":["old"]});
            for status in [503, 503, 204, 204, 204] {
                let mut request = http.accept().await;
                if request.header.starts_with("GET ") {
                    request.reply(200, document.clone()).await;
                    request = http.accept().await;
                }
                assert!(request.header.starts_with("PUT "));
                if status == 204 {
                    document = request.body.clone();
                }
                request.reply(status, json!({})).await;
            }
            document
        });
        let mut first = FailedWrites::default();
        let mut other = FailedWrites::default();
        first
            .set_agent_model(
                &backend,
                key.clone(),
                "build".into(),
                "fixture".into(),
                "local".into(),
            )
            .await;
        first.append(&backend, key.clone(), "first".into()).await;
        other
            .set_agent_model(
                &backend,
                key.clone(),
                "build".into(),
                "fixture".into(),
                "remote".into(),
            )
            .await;
        other.append(&backend, key.clone(), "other".into()).await;
        first.append(&backend, key, "second".into()).await;
        let document = exchange.await.unwrap();
        assert_eq!(
            document["messageHistory"],
            json!(["second", "first", "other", "old"])
        );
        assert_eq!(
            document["agentModelSelections"]["build"]["modelId"],
            "remote"
        );
    });
}

#[test]
fn review_input_failed_model_read_keeps_the_latest_choice() {
    use crate::files::test_http::Http;
    use serde_json::json;

    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo".into());
        let key = Project::Direct(backend.base.clone(), "/repo".into());
        let exchange = tokio::spawn(async move {
            let original = json!({"agentModelSelections":{
                "build":{"providerId":"fixture","modelId":"M0"}
            }});
            http.accept().await.reply(200, original.clone()).await;
            let first = http.accept().await;
            assert_eq!(first.body["agentModelSelections"]["build"]["modelId"], "M1");
            first.reply(503, json!({})).await;
            let failed = http.accept().await;
            assert!(failed.header.starts_with("GET "));
            failed.reply(503, json!({})).await;
            let refresh = http.accept().await;
            assert!(refresh.header.starts_with("GET "));
            refresh.reply(200, original).await;
            let last = http.accept().await;
            let body = last.body.clone();
            last.reply(204, json!({})).await;
            body
        });
        let mut writes = FailedWrites::default();
        for model in ["M1", "M2"] {
            writes
                .set_agent_model(
                    &backend,
                    key.clone(),
                    "build".into(),
                    "fixture".into(),
                    model.into(),
                )
                .await;
        }
        writes.append(&backend, key, "next".into()).await;
        let body = exchange.await.unwrap();
        assert_eq!(body["messageHistory"], json!(["next"]));
        assert_eq!(body["agentModelSelections"]["build"]["modelId"], "M2");
    });
}

#[test]
fn review_input_retry_preserves_a_repeated_prompt_after_refusal() {
    use crate::files::test_http::Http;
    use serde_json::json;

    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo".into());
        let key = Project::Direct(backend.base.clone(), "/repo".into());
        let exchange = tokio::spawn(async move {
            let original = json!({"messageHistory":["B","A"]});
            http.accept().await.reply(200, original.clone()).await;
            let first = http.accept().await;
            assert_eq!(first.body["messageHistory"], json!(["A", "B", "A"]));
            first.reply(503, json!({})).await;
            http.accept().await.reply(200, original).await;
            let last = http.accept().await;
            let history = last.body["messageHistory"].clone();
            last.reply(204, json!({})).await;
            history
        });
        let mut writes = FailedWrites::default();
        writes.append(&backend, key.clone(), "A".into()).await;
        writes.append(&backend, key, "C".into()).await;
        assert_eq!(exchange.await.unwrap(), json!(["C", "A", "B", "A"]));
    });
}

#[test]
fn review_input_lost_put_and_failed_get_keep_only_the_unsent_repeat() {
    use crate::files::test_http::Http;
    use serde_json::json;

    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo".into());
        let key = Project::Direct(backend.base.clone(), "/repo".into());
        let exchange = tokio::spawn(async move {
            http.accept()
                .await
                .reply(200, json!({"messageHistory":["B","A"]}))
                .await;
            let first = http.accept().await;
            assert_eq!(first.body["messageHistory"], json!(["A", "B", "A"]));
            drop(first); // Saved, but the reply never reached the client.
            let failed = http.accept().await;
            assert!(failed.header.starts_with("GET "));
            failed.reply(503, json!({})).await;
            let refresh = http.accept().await;
            assert!(refresh.header.starts_with("GET "));
            refresh
                .reply(200, json!({"messageHistory":["other","A","B","A"]}))
                .await;
            let last = http.accept().await;
            let history = last.body["messageHistory"].clone();
            last.reply(204, json!({})).await;
            history
        });
        let mut writes = FailedWrites::default();
        for text in ["A", "A", "C"] {
            writes.append(&backend, key.clone(), text.into()).await;
        }
        assert_eq!(
            exchange.await.unwrap(),
            json!(["C", "A", "other", "A", "B", "A"])
        );
    });
}

fn recall_after_failed_read(previous: &[&str], accepted: bool) -> Vec<String> {
    use crate::files::test_http::{Http, wait};
    use serde_json::json;

    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo".into());
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.composer.picker.bind(backend);
        let (wake, ready) = bounded(1);
        s.wake = std::sync::Arc::new(move || {
            let _ = wake.try_send(());
        });
        s.draft.focused = true;
        poll(&mut s);
        http.accept().await.reply(503, json!({})).await;
        wait(ready.recv()).await.unwrap();
        poll(&mut s);

        s.draft.replace_text("A");
        assert!(super::super::record_prompt_attempt(
            &mut s,
            "msg_a",
            "A".into()
        ));
        settle_recall(&mut s, "msg_a");
        s.draft.clear();
        s.draft.focused = false;
        poll(&mut s);
        http.accept()
            .await
            .reply(200, json!({"messageHistory":previous}))
            .await;
        let put = http.accept().await;
        assert!(put.header.starts_with("PUT "));
        let saved = put.body.clone();
        let mut expected = vec!["A"];
        expected.extend_from_slice(previous);
        assert_eq!(saved["messageHistory"], json!(expected));
        put.reply(if accepted { 204 } else { 503 }, json!({})).await;

        s.draft.focused = true;
        poll(&mut s);
        let refresh = http.accept().await;
        assert!(refresh.header.starts_with("GET "));
        let current = if accepted {
            saved
        } else {
            json!({"messageHistory":previous})
        };
        refresh.reply(200, current).await;
        while !s.prompt_history.persistence.loading.is_empty() {
            wait(ready.recv()).await.unwrap();
            poll(&mut s);
        }
        let mut recalled = Vec::new();
        let mut tx = rune::Tx::default();
        while super::super::can_browse(&s, true) {
            assert!(super::super::step(&mut s, true, true, &mut tx));
            recalled.push(s.draft.text.clone());
            assert!(recalled.len() <= MAX_ENTRIES);
        }
        recalled
    })
}

#[test]
fn final_input_refocus_recalls_a_persisted_local_prompt_once() {
    assert_eq!(recall_after_failed_read(&["B"], true), ["A", "B"]);
}

#[test]
fn final_input_refocus_keeps_a_real_repeat_of_the_local_prompt() {
    for accepted in [true, false] {
        assert_eq!(
            recall_after_failed_read(&["A", "B"], accepted),
            ["A", "A", "B"]
        );
    }
}

#[test]
fn quota_refused_prompt_does_not_put_or_falsely_confirm_and_preserves_admitted_entries() {
    use crate::files::test_http::wait;
    use serde_json::json;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
    };

    async fn accept_json(listener: &TcpListener) -> (TcpStream, String, serde_json::Value) {
        let (mut socket, _) = wait(listener.accept()).await.unwrap();
        let mut header_bytes = Vec::new();
        while !header_bytes.ends_with(b"\r\n\r\n") {
            header_bytes.push(wait(socket.read_u8()).await.unwrap());
        }
        let header = String::from_utf8(header_bytes).unwrap();
        let length = header
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once(':')?;
                key.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().unwrap())
            })
            .unwrap_or(0);
        let mut body = vec![0; length];
        if length > 0 {
            wait(socket.read_exact(&mut body)).await.unwrap();
        }
        let parsed = if body.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_slice(&body).unwrap()
        };
        (socket, header, parsed)
    }

    async fn reply_json(mut socket: TcpStream, status: u16, body: serde_json::Value) {
        let bytes = if status == 204 {
            Vec::new()
        } else {
            serde_json::to_vec(&body).unwrap()
        };
        let header = format!(
            "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len()
        );
        wait(socket.write_all(header.as_bytes())).await.unwrap();
        wait(socket.write_all(&bytes)).await.unwrap();
    }

    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut backend =
            Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
                .await
                .unwrap();
        backend.session_directory = Some("/repo".into());
        let key = Project::Direct(backend.base.clone(), "/repo".into());
        let heavy_models = json!({
            "build": {
                "providerId": "fixture",
                "modelId": "m".repeat(500 * 1024)
            }
        });
        let big = "x".repeat(600 * 1024);
        let exchange = tokio::spawn(async move {
            // Scenario A: single prompt exceeds remaining budget with heavy agentModelSelections.
            let (socket, header, _) = accept_json(&listener).await;
            assert!(header.starts_with("GET "));
            reply_json(
                socket,
                200,
                json!({ "messageHistory": ["old"], "agentModelSelections": heavy_models }),
            )
            .await;

            // Scenario B: failed GET queues big + small; if Scenario A had issued a PUT, this
            // accept would observe "PUT " instead of Scenario B's "GET ".
            let (socket, header, _) = accept_json(&listener).await;
            assert!(
                header.starts_with("GET "),
                "quota-refused prompt must not issue a redundant PUT: {header}"
            );
            reply_json(socket, 503, json!({})).await;
            let (socket, header, _) = accept_json(&listener).await;
            assert!(header.starts_with("GET "));
            reply_json(
                socket,
                200,
                json!({ "messageHistory": ["old"], "agentModelSelections": heavy_models }),
            )
            .await;
            let (socket, header, body) = accept_json(&listener).await;
            assert!(header.starts_with("PUT "));
            let history = body["messageHistory"].clone();
            reply_json(socket, 204, json!({})).await;
            history
        });

        let mut writes = FailedWrites::default();
        writes.append(&backend, key.clone(), big.clone()).await;
        assert!(writes.written.is_empty());
        assert!(writes.pending.is_empty());

        writes.append(&backend, key.clone(), big.clone()).await;
        assert_eq!(writes.pending.len(), 1);
        writes.append(&backend, key.clone(), "small".into()).await;
        assert_eq!(exchange.await.unwrap(), json!(["small", "old"]));
        let confirmed = FailedWrites::take(&mut writes.written, &key);
        assert_eq!(confirmed, vec![fingerprint("small")]);
        assert!(!confirmed.contains(&fingerprint(&big)));
    });
}

#[test]
fn explicit_server_clear_does_not_resurrect_deleted_history_or_models_on_retry() {
    use crate::files::test_http::Http;
    use serde_json::json;

    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo".into());
        let key = Project::Direct(backend.base.clone(), "/repo".into());
        let exchange = tokio::spawn(async move {
            let initial = json!({
                "messageHistory": ["old"],
                "agentModelSelections": {
                    "build": { "providerId": "fixture", "modelId": "M0" }
                }
            });
            http.accept().await.reply(200, initial.clone()).await;
            http.accept().await.reply(503, json!({})).await;
            http.accept().await.reply(200, initial).await;
            http.accept().await.reply(503, json!({})).await;

            // Server document was explicitly cleared (DELETE /api/storage/instances/:id).
            let refresh = http.accept().await;
            assert!(refresh.header.starts_with("GET "));
            refresh
                .reply(
                    200,
                    json!({ "messageHistory": [], "agentModelSelections": {} }),
                )
                .await;
            let put = http.accept().await;
            assert!(put.header.starts_with("PUT "));
            let body = put.body.clone();
            put.reply(204, json!({})).await;
            body
        });

        let mut writes = FailedWrites::default();
        writes
            .set_agent_model(
                &backend,
                key.clone(),
                "build".into(),
                "fixture".into(),
                "M1".into(),
            )
            .await;
        writes.append(&backend, key.clone(), "local".into()).await;
        writes.append(&backend, key, "after-clear".into()).await;

        let body = exchange.await.unwrap();
        assert_eq!(body["messageHistory"], json!(["after-clear", "local"]));
        assert_eq!(body["agentModelSelections"], json!({}));
    });
}
