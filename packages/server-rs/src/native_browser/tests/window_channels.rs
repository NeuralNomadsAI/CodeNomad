use super::super::*;
use super::app;
use axum::middleware::from_fn_with_state;
use serde_json::json;
use std::sync::atomic::Ordering;
use tokio::net::TcpListener;

#[tokio::test]
async fn leased_secondary_window_serves_the_session_after_the_first_leaves() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let dir = crate::shared::test_dir("browser-holds-secondary-window");
    let app = app(&dir, addr.port(), addr);
    app.native_browser.fixture_host.store(true, Ordering::Relaxed);
    let stop = CancellationToken::new();
    let router = routes().layer(from_fn_with_state(app.clone(), crate::auth::admit)).with_state(app.clone());
    let server = tokio::spawn(crate::shared::serve_local(listener, router, stop.clone(), || {}));
    let sweep = tokio::spawn(Holds::run(app.clone(), stop.clone()));
    let http = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(8)).build().unwrap();
    let lease = |id| format!("http://{addr}{PREFIX}{id}");
    let first = lease(Uuid::new_v4());
    let second = lease(Uuid::new_v4());
    for (hold, workspace) in [(&first, "first"), (&second, "second")] {
        assert_eq!(
            http.put(hold)
                .header(channel::HEADER, "1")
                .json(&json!({"workspaceId":workspace,"sessionId":"ses_test"}))
                .send()
                .await
                .unwrap()
                .status(),
            Status::NO_CONTENT,
        );
    }
    // The first window still owns the preview while it is off-site. The newer empty hold
    // must not receive the open, even though neither window exposes a readable page.
    let first_channel = format!("{first}/channel");
    let channel_address = format!("{second}/channel");
    let answer_probe = |address: String, value: Value| {
        let http = http.clone();
        async move {
            let request: Value = http.get(&address).send().await.unwrap().json().await.unwrap();
            assert_eq!(request["method"], "browser.probe");
            let reply = json!({"type":"ok","value":value});
            assert_eq!(
                http.post(&address).json(&json!({"id":request["id"], "reply":reply})).send().await.unwrap().status(),
                Status::NO_CONTENT,
            );
        }
    };
    let owner = async {
        answer_probe(first_channel.clone(), json!({"owns":true,"available":false,"hasPreview":true})).await;
        let request: Value = http.get(&first_channel).send().await.unwrap().json().await.unwrap();
        assert_eq!(request["params"]["command"]["action"], "open");
        assert_eq!(
            http.post(&first_channel)
                .json(&json!({"id":request["id"], "reply":{"type":"error","message":"fixture refused navigation"}}))
                .send()
                .await
                .unwrap()
                .status(),
            Status::NO_CONTENT,
        );
    };
    let open = async {
        let mut tab = tab::Tab::new("ses_test", &app.native_browser);
        let result = tab
            .run(
                &json!({"action":{"type":"tabs.open", "url":"https://example.test/"}}),
                &["first".into(), "second".into()],
            )
            .await;
        assert_eq!(result["message"], "fixture refused navigation");
    };
    tokio::join!(
        owner,
        answer_probe(channel_address.clone(), json!({"owns":true,"available":false,"hasPreview":false})),
        open
    );
    let list_duplicate = async {
        let mut tab = tab::Tab::new("ses_test", &app.native_browser);
        let result = tab.run(&json!({"action":{"type":"tabs.list"}}), &["first".into(), "second".into()]).await;
        assert_eq!(result["result"]["value"]["tabs"][0]["url"], "https://active.test/");
    };
    tokio::join!(
        answer_probe(
            first_channel,
            json!({"owns":true,"hasPreview":true,"activePreview":true,"available":true,
            "target":"first:1","registration":"first","url":"https://active.test/"})
        ),
        answer_probe(
            channel_address.clone(),
            json!({"owns":true,"hasPreview":true,"available":true,
            "target":"second:1","registration":"second","url":"https://other.test/"})
        ),
        list_duplicate,
    );
    assert_eq!(http.delete(first).send().await.unwrap().status(), Status::NO_CONTENT);
    let ready = json!({"owns":true,"available":true,"target":"secondary:1","registration":"secondary","url":"https://example.test/"});
    let view = async {
        for (index, expected) in [
            "browser.probe",
            "browser.execute",
            "browser.probe",
            "browser.probe",
            "browser.execute",
            "browser.probe",
            "browser.probe",
            "browser.probe",
        ]
        .into_iter()
        .enumerate()
        {
            let request: Value = http.get(&channel_address).send().await.unwrap().json().await.unwrap();
            assert_eq!(request["method"], expected);
            assert_eq!(request["params"]["workspaceIDs"], json!(["second"]));
            let value = if expected == "browser.probe" {
                let mut probe = ready.clone();
                probe["fileUpload"] = json!(matches!(index, 3 | 5 | 6));
                probe["proxied"] = json!(index == 6);
                probe
            } else {
                assert_eq!(request["params"]["target"], "secondary:1");
                match request["params"]["command"]["action"].as_str() {
                    Some("snapshot") => json!({"snapshot":"- heading \"Secondary\"","url":"https://example.test/"}),
                    Some("upload") => {
                        assert_eq!(
                            request["params"]["command"],
                            json!({"action":"upload","ref":"e1","files":[{"name":"CV.pdf","data":"YWJj"}]})
                        );
                        json!({"url":"https://example.test/"})
                    }
                    other => panic!("unexpected command {other:?}"),
                }
            };
            assert_eq!(
                http.post(&channel_address)
                    .json(&json!({"id":request["id"], "reply":{"type":"ok","value":value}}))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                Status::NO_CONTENT,
            );
        }
    };
    let run = async {
        let mut tab = tab::Tab::new("ses_test", &app.native_browser);
        let owners = ["second".into()];
        let snapshot = tab.run(&json!({"action":{"type":"snapshot"}}), &owners).await;
        assert_eq!(snapshot["result"]["value"]["content"], "- heading \"Secondary\"");
        let tab_id = snapshot["result"]["value"]["tab"]["id"].clone();
        let command = json!({
            "action":{"type":"files.upload","tabID":tab_id,"ref":"@e1","paths":["../CV.pdf"]},
            "files":[{"name":"CV.pdf","data":"YWJj"}]
        });
        assert_eq!(tab.run(&command, &owners).await["code"], "unsupported");
        let upload = tab.run(&command, &owners).await;
        assert_eq!(upload["result"]["value"]["id"], tab_id);
        for upload_hint in [true, false, false] {
            let drop = tab
                .run(&json!({"action":{"type":"files.drop","tabID":tab_id,"ref":"e1","paths":["CV.pdf"]}}), &owners)
                .await;
            assert_eq!(drop["code"], "unsupported");
            let message = drop["message"].as_str().unwrap();
            assert_eq!(message.contains("files.upload with that input's ref"), upload_hint);
            assert_eq!(message.contains("<input type=file>"), upload_hint);
            assert!(message.to_ascii_lowercase().contains("attach the file manually"));
        }
    };
    tokio::join!(view, run);
    assert_eq!(http.delete(second).send().await.unwrap().status(), Status::NO_CONTENT);
    assert_eq!(http.get(channel_address).send().await.unwrap().status(), Status::NOT_FOUND);
    stop.cancel();
    sweep.await.unwrap();
    server.await.unwrap().unwrap();
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn channel_accepts_large_screenshot_reply_above_default_body_limit() {
    let dir = std::env::temp_dir().join(format!("cn-nb-channel-limit-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = app(&dir, addr.port(), ([127, 0, 0, 1], 9).into());
    let server_app = app.clone();
    let server = tokio::spawn(async move {
        let routes = routes().layer(from_fn_with_state(server_app.clone(), crate::auth::admit)).with_state(server_app);
        axum::serve(listener, routes.into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap();
    });

    let http = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(10)).build().unwrap();
    let hold_id = Uuid::new_v4();
    let hold = format!("http://{addr}{PREFIX}{hold_id}");
    assert_eq!(
        http.put(&hold)
            .header(channel::HEADER, "1")
            .json(&json!({"workspaceId":"w-large","sessionId":"ses_large"}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::NO_CONTENT,
    );
    let channel_url = format!("{hold}/channel");
    let window = app.native_browser.channel(hold_id).unwrap();
    // Simulate a ~3 MiB base64 PNG reply (> Axum's 2 MiB default limit, well under the 5 MiB PNG / 8 MiB snapshot limits).
    let large_payload = "A".repeat(3 * 1024 * 1024);
    let expected_len = large_payload.len();
    let responder = async {
        let request: Value = http.get(&channel_url).send().await.unwrap().json().await.unwrap();
        let response = http
            .post(&channel_url)
            .json(&json!({
                "id": request["id"],
                "reply": { "type": "ok", "value": { "data": large_payload } }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), Status::NO_CONTENT, "expected large channel reply to succeed");
    };
    let caller = async {
        let reply = window
            .call("browser.execute", json!({"command": {"action": "screenshot"}}), Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(reply["data"].as_str().map(str::len), Some(expected_len));
    };
    tokio::join!(responder, caller);

    server.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_preview_opened_from_another_computer_shows_this_ones_page_and_the_agent_joins_the_user() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let dir = crate::shared::test_dir("browser-holds-other-computer");
    let app = app(&dir, addr.port(), addr);
    let stop = CancellationToken::new();
    let router = routes().layer(from_fn_with_state(app.clone(), crate::auth::admit)).with_state(app.clone());
    let server = tokio::spawn(crate::shared::serve_local(listener, router, stop.clone(), || {}));
    let http = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(8)).build().unwrap();
    let (here, there) = (Uuid::new_v4(), Uuid::new_v4());
    // The other computer's window is the latest.
    for (id, workspace, local) in [(here, "here", true), (there, "there", false)] {
        let target = Target { local, ..super::target(workspace, "ses_test") };
        app.native_browser.acquire(&app, id, target, true).unwrap();
    }
    let answer = |id: Uuid, method: &'static str, reply: Value| {
        let http = http.clone();
        async move {
            let address = format!("http://{addr}{PREFIX}{id}/channel");
            let request: Value = http.get(&address).send().await.unwrap().json().await.unwrap();
            assert_eq!(request["method"], method);
            let sent = http.post(&address).json(&json!({"id":request["id"], "reply":reply})).send().await.unwrap();
            assert_eq!(sent.status(), Status::NO_CONTENT);
        }
    };
    let page = |url: &str, proxied: bool, active: bool| {
        json!({"type":"ok","value":{"owns":true,"hasPreview":true,"activePreview":active,"available":true,
            "target":url,"registration":url,"url":url,"proxied":proxied}})
    };
    let preview = || async {
        let request = axum::http::Request::post("/api/previews")
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(r#"{"sessionId":"ses_test","url":"http://localhost:3000/","openPage":true}"#))
            .unwrap();
        crate::previews::create(State(app.clone()), request).await.unwrap().0["targetUrl"].clone()
    };
    let (shown, ()) =
        tokio::join!(preview(), answer(here, "browser.probe", page("http://localhost:5173/cart", false, false)));
    assert_eq!(shown, "http://localhost:5173/cart");
    // A page this computer itself relays belongs to a third one.
    let (shown, ()) =
        tokio::join!(preview(), answer(here, "browser.probe", page("http://localhost:5173/", true, true)));
    assert_eq!(shown, "http://localhost:3000/");

    let owners = ["here".to_owned(), "there".to_owned()];
    let agent_page = |here_active: bool, there_active: bool| {
        let (app, answer, page, owners) = (&app, &answer, &page, &owners);
        async move {
            let list = json!({"action":{"type":"tabs.list"}});
            let mut tab = tab::Tab::new("ses_test", &app.native_browser);
            let (listed, (), ()) = tokio::join!(
                tab.run(&list, owners),
                answer(here, "browser.probe", page("http://here.test/", false, here_active)),
                answer(there, "browser.probe", page("http://there.test/", true, there_active)),
            );
            listed["result"]["value"]["tabs"][0]["url"].clone()
        }
    };
    // The user looks at the other computer; then at both, where this one breaks the tie.
    assert_eq!(agent_page(false, true).await, "http://there.test/");
    assert_eq!(agent_page(true, true).await, "http://here.test/");
    // Once the agent worked in the other computer's window, it stays there.
    let mut tab = tab::Tab::new("ses_test", &app.native_browser);
    let read = json!({"action":{"type":"snapshot"}});
    let (read, ()) = tokio::join!(tab.run(&read, &owners[1..]), async {
        answer(there, "browser.probe", page("http://there.test/", true, true)).await;
        let snapshot = json!({"type":"ok","value":{"snapshot":"- heading","url":"http://there.test/"}});
        answer(there, "browser.execute", snapshot).await;
    });
    assert_eq!(read["result"]["value"]["content"], "- heading");
    assert_eq!(agent_page(true, true).await, "http://there.test/");
    assert_eq!(agent_page(true, false).await, "http://here.test/");
    stop.cancel();
    server.await.unwrap().unwrap();
    drop(app);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn the_agent_follows_the_tab_the_last_message_came_from() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let dir = crate::shared::test_dir("browser-holds-last-tab");
    let app = app(&dir, addr.port(), addr);
    let stop = CancellationToken::new();
    let router = routes().layer(from_fn_with_state(app.clone(), crate::auth::admit)).with_state(app.clone());
    let server = tokio::spawn(crate::shared::serve_local(listener, router, stop.clone(), || {}));
    let http = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(8)).build().unwrap();
    let (pc, tablet) = (Uuid::new_v4(), Uuid::new_v4());
    for (id, name, local) in [(pc, "pc", true), (tablet, "tablet", false)] {
        let target = Target { local, ..super::target(name, "ses_test") };
        app.native_browser.acquire(&app, id, target, true).unwrap();
    }
    let answer = |id: Uuid, value: Value| {
        let http = http.clone();
        async move {
            let address = format!("http://{addr}{PREFIX}{id}/channel");
            let request: Value = http.get(&address).send().await.unwrap().json().await.unwrap();
            // A null value is a missed probe.
            let reply = if value.is_null() {
                json!({"type":"error","message":"busy"})
            } else {
                json!({"type":"ok","value":value})
            };
            let reply = json!({"id":request["id"], "reply":reply});
            assert_eq!(http.post(&address).json(&reply).send().await.unwrap().status(), Status::NO_CONTENT);
            request
        }
    };
    let page = |name: &str, active: bool| {
        json!({"owns":true,"hasPreview":true,"available":true,"activePreview":active,"popupCapable":true,"proxied":false,
            "target":format!("{name}:1"),"registration":name,"url":format!("http://{name}.test/")})
    };
    let empty = json!({"owns":true,"hasPreview":false,"available":false});
    let owners = ["pc".to_owned(), "tablet".to_owned()];

    for (writer, other, name, stranger) in [(tablet, pc, "tablet", "pc"), (pc, tablet, "pc", "tablet")] {
        crate::last_tab::note(&app, "ses_test", name);
        let url = format!("http://{name}.test/");

        // The other page is in front of its user: the tab the message came from still wins.
        let mut tab = tab::Tab::new("ses_test", &app.native_browser);
        let list = json!({"action":{"type":"tabs.list"}});
        let (listed, _, _) = tokio::join!(
            tab.run(&list, &owners),
            answer(writer, page(name, false)),
            answer(other, page(stranger, true)),
        );
        assert_eq!(listed["result"]["value"]["tabs"][0]["url"], url);

        // Without a page there, the opening is a first one in that tab, not a child of the other page.
        let mut tab = tab::Tab::new("ses_test", &app.native_browser);
        let open = json!({"action":{"type":"tabs.open", "url":"https://example.test/"}});
        let (opened, command, _) = tokio::join!(
            tab.run(&open, &owners),
            async {
                answer(writer, empty.clone()).await;
                let done = json!({"registration":name,"target":format!("{name}:1")});
                let command = answer(writer, done).await;
                answer(writer, page(name, false)).await;
                command
            },
            answer(other, page(stranger, true)),
        );
        assert_eq!(command["params"]["command"]["action"], "open");
        assert_eq!(opened["result"]["value"]["url"], url);
    }

    // The agent fills a form in the PC's tab while the user writes from the tablet.
    let plain = |name: &str| {
        let mut page = page(name, false);
        page["popupCapable"] = json!(false);
        page
    };
    let owners = ["pc".to_owned(), "tablet".to_owned(), "back".to_owned()];
    let mut tab = tab::Tab::new("ses_test", &app.native_browser);
    let list = json!({"action":{"type":"tabs.list"}});
    let (listed, _, _) =
        tokio::join!(tab.run(&list, &owners), answer(pc, plain("pc")), answer(tablet, plain("tablet")));
    let form = listed["result"]["value"]["tabs"][0]["id"].clone();
    crate::last_tab::note(&app, "ses_test", "tablet");
    let click = json!({"action":{"type":"click","tabID":form,"ref":"e1"}});
    let (clicked, command, _) = tokio::join!(
        tab.run(&click, &owners),
        async {
            answer(pc, plain("pc")).await;
            answer(pc, json!({"url":"http://pc.test/"})).await
        },
        answer(tablet, plain("tablet")),
    );
    assert_eq!(command["params"]["target"], "pc:1");
    assert_eq!(clicked["result"]["value"]["id"], form);
    let state = tab.state();
    assert_eq!(state["tabs"][0]["url"], "http://tablet.test/");
    assert_eq!(state["focusedTabID"], state["tabs"][0]["id"]);
    assert_eq!(state["tabs"][1]["id"], form);

    // The next page opens on the tablet.
    let open = json!({"action":{"type":"tabs.open", "url":"https://example.test/"}});
    let (_, command, _) = tokio::join!(
        tab.run(&open, &owners),
        async {
            answer(tablet, plain("tablet")).await;
            let command = answer(tablet, json!({"registration":"tablet","target":"tablet:1"})).await;
            answer(tablet, plain("tablet")).await;
            command
        },
        answer(pc, plain("pc")),
    );
    assert_eq!(command["params"]["command"]["action"], "open");

    // The PC's tab is cut off: its page fails, and nothing goes to the tablet instead.
    let failed = |outcome: Value| outcome["message"].as_str().unwrap().starts_with("No matching tab");
    app.native_browser.release(pc);
    let (cut, _) = tokio::join!(tab.run(&click, &owners), answer(tablet, plain("tablet")));
    assert!(failed(cut));
    // Reconnected, the same page keeps its ID; closed, it is gone.
    let back = Uuid::new_v4();
    app.native_browser.acquire(&app, back, super::target("back", "ses_test"), true).unwrap();
    let (listed, _, _) =
        tokio::join!(tab.run(&list, &owners), answer(back, plain("pc")), answer(tablet, plain("tablet")));
    assert_eq!(listed["result"]["value"]["tabs"][1]["id"], form);
    let (closed, _, _) = tokio::join!(tab.run(&click, &owners), answer(back, empty), answer(tablet, plain("tablet")));
    assert!(failed(closed));

    // The written tab misses a probe: nothing opens elsewhere, and its page keeps its generation.
    let (before, _, _) =
        tokio::join!(tab.run(&list, &owners), answer(back, plain("pc")), answer(tablet, plain("tablet")));
    let (opened, _, _) = tokio::join!(tab.run(&open, &owners), answer(back, plain("pc")), answer(tablet, Value::Null));
    assert!(opened["message"].as_str().unwrap().starts_with("Could not verify"));
    let (after, _, _) =
        tokio::join!(tab.run(&list, &owners), answer(back, plain("pc")), answer(tablet, plain("tablet")));
    assert_eq!(after["result"]["value"]["tabs"][0], before["result"]["value"]["tabs"][0]);
    stop.cancel();
    server.await.unwrap().unwrap();
    drop(app);
    let _ = std::fs::remove_dir_all(dir);
}
