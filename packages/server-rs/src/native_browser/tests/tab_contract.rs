use super::super::*;
use super::target;
use serde_json::json;
use std::sync::atomic::Ordering;

#[tokio::test]
async fn browser_dispatch_targets_verified_workspaces_and_does_not_retarget_stale_commands() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let captured = calls.clone();
    crate::host::native_parent::tests::REQUEST.scope(Box::new(move |method, params| {
        captured.lock().unwrap().push((method.to_owned(), params.clone()));
        Ok(if method == "browser.probe" {
            json!({"available":true, "target":"witness:1", "registration":"guest", "url":"https://example.test/"})
        } else {
            json!({"url":"https://example.test/", "registration":"guest"})
        })
    }), async {
        let holds = Holds::default();
        holds.registry.lock().unwrap().put(Uuid::new_v4(), target("verified", "ses_test"), Instant::now(), false).unwrap();
        let mut tab = tab::Tab::new("ses_test", &holds);
        let owners = ["verified".into()];
        let opened = tab.run(&json!({"action":{"type":"tabs.open", "url":"https://example.test/"}}), &owners).await;
        assert_eq!(opened["type"], "success");
        let stale = tab.run(&json!({"action":{"type":"snapshot"}, "generation":0}), &owners).await;
        assert_eq!(stale["code"], "document_changed");
        let wrong_tab = tab.run(&json!({"action":{"type":"navigate", "tabID":"retired", "url":"https://example.test/"}}), &owners).await;
        assert_eq!(wrong_tab["type"], "failure");
        let unsafe_url = tab.run(&json!({"action":{"type":"tabs.open", "url":"https://user:password@example.test/"}}), &owners).await;
        assert_eq!(unsafe_url["code"], "unsupported");
    }).await;
    let calls = calls.lock().unwrap();
    assert!(calls.iter().all(|(_, params)| params["workspaceIDs"] == json!(["verified"])));
    let executes: Vec<_> = calls.iter().filter(|(method, _)| method == "browser.execute").collect();
    assert_eq!(executes.len(), 1);
    assert_eq!(
        executes[0].1,
        json!({"sessionID":"ses_test","workspaceIDs":["verified"],"command":{"action":"open","url":"https://example.test/"}})
    );
}

#[tokio::test]
async fn opening_without_an_address_keeps_the_page_there() {
    let commands = Arc::new(Mutex::new(Vec::new()));
    let captured = commands.clone();
    let host = move |method: &str, params: &Value| {
        if method != "browser.probe" {
            captured.lock().unwrap().push(params["command"].clone());
        }
        Ok(json!({"available":true, "target":"guest:1", "registration":"guest", "url":"https://example.test/"}))
    };
    crate::host::native_parent::tests::REQUEST
        .scope(Box::new(host), async {
            let holds = Holds::default();
            holds.registry.lock().unwrap().put(Uuid::new_v4(), target("w", "s"), Instant::now(), false).unwrap();
            let mut tab = tab::Tab::new("s", &holds);
            let owners = ["w".into()];
            let listed = tab.run(&json!({"action":{"type":"tabs.list"}}), &owners).await;
            let page = &listed["result"]["value"]["tabs"][0];
            for action in [json!({"type":"tabs.open"}), json!({"type":"tabs.open", "url":"about:blank"})] {
                let opened = tab.run(&json!({ "action": action }), &owners).await;
                assert_eq!(opened["result"]["value"]["id"], page["id"], "{opened}");
                assert_eq!(opened["result"]["value"]["generation"], page["generation"]);
            }
        })
        .await;
    assert_eq!(*commands.lock().unwrap(), vec![json!({"action":"open"}); 2]);
}

#[test]
fn helpers_match_opencode_check_state_url_glob_and_key_refusal_rules() {
    assert_eq!(tab::check_state(r#"- checkbox "Accept [e1] checked" [e1] unchecked"#, "e1"), Some("unchecked"));
    assert_eq!(tab::check_state(r#"- checkbox "Terms" [e2] checked"#, "e2"), Some("checked"));
    assert_eq!(tab::check_state(r#"- checkbox "Partial" [e3] checked=mixed"#, "e3"), Some("checked=mixed"));
    assert_eq!(tab::check_state(r#"- button "Submit" [e4]"#, "e4"), None);

    assert!(tab::matches_url("https://app.example.test/dashboard/1", "dashboard"));
    assert!(tab::matches_url("https://app.example.test/dashboard/1", "**/dashboard/*"));
    assert!(!tab::matches_url("https://app.example.test/settings", "**/dashboard/*"));

    for blocked in
        ["Control+C", "Meta+v", "Mod+x", "Shift+Insert", "Ctrl+Insert", "Shift+Delete", "Shift+F10", "ContextMenu"]
    {
        assert!(tab::key_refusal(blocked).is_some(), "expected refusal for {blocked}");
    }
    for allowed in ["Enter", "Shift+Tab", "Control+K", "ArrowDown", "Escape"] {
        assert!(tab::key_refusal(allowed).is_none(), "unexpected refusal for {allowed}");
    }
}

#[tokio::test]
async fn interactive_commands_wait_diagnostics_and_error_codes_match_dev_contract() {
    let executed = Arc::new(Mutex::new(Vec::<Value>::new()));
    let log = executed.clone();
    let checked = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let checked_flag = checked.clone();
    let webkit = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let webkit_flag = webkit.clone();
    let probe_url = Arc::new(Mutex::new(String::from("https://example.test/start")));
    let url_cell = probe_url.clone();
    let witness = Arc::new(Mutex::new(String::from("witness:1")));
    let witness_cell = witness.clone();

    crate::host::native_parent::tests::REQUEST.scope(
        Box::new(move |method, params| {
            if method == "browser.probe" {
                return Ok(json!({
                    "available": true,
                    "target": *witness_cell.lock().unwrap(),
                    "registration": "guest",
                    "url": *url_cell.lock().unwrap(),
                    "title": "Example",
                    "loading": false,
                    "canGoBack": true,
                    "canGoForward": false,
                }));
            }
            let cmd = params["command"].clone();
            log.lock().unwrap().push(cmd.clone());
            match cmd["action"].as_str().unwrap_or("") {
                "press" | "screenshot" | "type" if webkit_flag.load(Ordering::Relaxed) => {
                    Err("This browser action is not supported on this platform".into())
                }
                "click" if cmd["ref"] == "e_stale" => Err("Unknown or stale ref in this preview".into()),
                "click" if cmd["ref"] == "e_file" => Err("e_file opens a native file picker, which agent actions cannot use".into()),
                "click" if cmd["ref"] == "e_link" => {
                    *url_cell.lock().unwrap() = "https://example.test/next".into();
                    *witness_cell.lock().unwrap() = "witness:2".into();
                    Ok(json!({ "url": "https://example.test/start", "pageChanged": true }))
                }
                "click" if cmd["ref"] == "e_box" => {
                    checked_flag.store(true, Ordering::Relaxed);
                    Ok(json!({ "url": *url_cell.lock().unwrap() }))
                }
                "snapshot" if cmd["ref"] == "e_box" => {
                    let state = if checked_flag.load(Ordering::Relaxed) { "checked" } else { "unchecked" };
                    Ok(json!({ "snapshot": format!(r#"- checkbox "Agree" [e_box] {state}"#), "url": *url_cell.lock().unwrap() }))
                }
                "checked" if cmd["ref"] == "e_box" => {
                    Ok(json!({ "checked": checked_flag.load(Ordering::Relaxed), "url": *url_cell.lock().unwrap() }))
                }
                "evaluate" if cmd["script"] == "large" => Ok(json!({ "value": "a".repeat(100 * 1024) })),
                "evaluate" => Ok(json!({ "value": { "seen": cmd["ref"] }, "url": *url_cell.lock().unwrap() })),
                "hover" | "drag" | "type" | "select" | "scroll" | "press" => {
                    Ok(json!({ "url": *url_cell.lock().unwrap() }))
                }
                "back" | "forward" | "reload" => {
                    Ok(json!({ "url": *url_cell.lock().unwrap(), "registration": "guest", "target": *witness_cell.lock().unwrap() }))
                }
                "screenshot" => {
                    Ok(json!({ "image": { "mime": "image/png", "data": "iVBORw0KGgo=" }, "url": *url_cell.lock().unwrap() }))
                }
                "wait" => {
                    if cmd["text"] == "missing" {
                        Err("\"missing\" did not appear within 50 ms".into())
                    } else {
                        Ok(json!({ "found": true, "waitedMs": 1, "url": *url_cell.lock().unwrap() }))
                    }
                }
                "diagnostics" => Ok(json!({
                    "epoch": "1:1",
                    "events": [
                        {
                            "method": "Runtime.consoleAPICalled",
                            "params": { "executionContextId": 1, "type": "warning", "args": [{ "value": "heads up" }] }
                        },
                        {
                            "method": "Network.requestWillBeSent",
                            "params": {
                                "requestId": "req1",
                                "timestamp": 1.0,
                                "wallTime": 100.0,
                                "type": "Fetch",
                                "request": { "url": "https://example.test/api/data", "method": "GET", "headers": { "Authorization": "Bearer secret" } }
                            }
                        },
                        {
                            "method": "Network.responseReceived",
                            "params": {
                                "requestId": "req1",
                                "response": { "status": 200, "mimeType": "application/json", "headers": { "Content-Type": "application/json" } }
                            }
                        },
                        {
                            "method": "Network.loadingFinished",
                            "params": { "requestId": "req1", "timestamp": 1.05 }
                        }
                    ],
                    "next": 4,
                    "lost": { "messages": 0, "requests": 0 },
                    "lostRequests": [],
                    "more": false,
                    "contexts": [{ "id": 1, "page": true }],
                })),
                "response-body" => Ok(json!({ "body": "{\"ok\":true}", "base64Encoded": false })),
                other => Err(format!("unexpected test action {other}")),
            }
        }),
        async {
            let holds = Holds::default();
            holds.registry.lock().unwrap().put(Uuid::new_v4(), target("verified", "ses_test"), Instant::now(), false).unwrap();
            let mut tab = tab::Tab::new("ses_test", &holds);
            let owners = ["verified".into()];

            // Check & fill_form
            let res = tab.run(&json!({"action":{"type":"check","ref":"@e_box","checked":true}}), &owners).await;
            assert_eq!(res["type"], "success");
            assert!(checked.load(Ordering::Relaxed));

            let form = tab.run(&json!({"action":{"type":"fill_form","fields":[
                {"type":"text","ref":"e1","value":"Élodie"},
                {"type":"select","ref":"e2","values":["opt1"]},
                {"type":"check","ref":"e_box","checked":true}
            ]}}), &owners).await;
            assert_eq!(form["type"], "success");
            assert!(executed.lock().unwrap().iter().any(|cmd| cmd["action"] == "type" && cmd["text"] == "Élodie"));

            let evaluate = |script: &str| json!({"action":{
                "type":"evaluate","tabID":tab.state()["focusedTabID"],"script":script,"ref":"@e4"
            }, "generation":tab.state()["tabs"][0]["generation"]});
            let script = evaluate("el => el.id");
            let large = evaluate("large");
            let evaluated = tab.run(&script, &owners).await;
            assert_eq!(evaluated["result"]["value"]["tab"], tab.state()["tabs"][0]);
            assert_eq!(evaluated["result"]["value"]["value"], json!({ "seen": "e4" }));
            assert_eq!(tab.run(&large, &owners).await["code"], "operation_failed");
            let script_claim = tab.claim(&script, &evaluated).unwrap();

            // Interactive actions: hover, drag, fill, select, scroll, press, back, reload
            for action in [
                json!({"type":"hover","ref":"@e1"}),
                json!({"type":"drag","from":"e1","to":"e2"}),
                json!({"type":"fill","ref":"e1","text":"hi"}),
                json!({"type":"select","ref":"e2","values":["a"]}),
                json!({"type":"scroll","deltaX":0,"deltaY":120}),
                json!({"type":"press","key":"Enter"}),
                json!({"type":"back"}),
                json!({"type":"reload"}),
            ] {
                let out = tab.run(&json!({"action": action}), &owners).await;
                assert_eq!(out["type"], "success", "failed action {action}: {out}");
            }

            // Screenshot
            let shot = tab.run(&json!({"action":{"type":"screenshot"}}), &owners).await;
            assert_eq!(shot["type"], "success");
            assert_eq!(shot["result"]["files"][0]["mime"], "image/png");

            webkit.store(true, Ordering::Relaxed);
            for action in [json!({"type":"press","key":"Enter"}), json!({"type":"screenshot"})] {
                let refused = tab.run(&json!({"action":action}), &owners).await;
                assert_eq!(refused["code"], "unsupported");
                let message = refused["message"].as_str().unwrap();
                assert!(message.contains("not available in the CodeNomad browser"));
                assert!(message.contains("Windows Rune") && message.contains("Use snapshot or find"));
            }
            for action in [
                json!({"type":"fill","ref":"e1","text":"Grace"}),
                json!({"type":"fill_form","fields":[{"type":"text","ref":"e1","value":"Grace"}]}),
            ] {
                let refused = tab.run(&json!({"action":action}), &owners).await;
                assert_eq!(refused["code"], "unsupported");
                assert!(refused["message"].as_str().unwrap().ends_with("Native text entry requires Windows Rune (WebView2)."));
            }

            // Clipboard shortcut refusal
            let refused = tab.run(&json!({"action":{"type":"press","key":"Control+C"}}), &owners).await;
            assert_eq!(refused["code"], "operation_failed");
            assert!(refused["message"].as_str().unwrap().contains("not available in the CodeNomad browser"));
            assert!(refused["message"].as_str().unwrap().contains("fill or fill_form"));

            // Stale ref -> stale_ref
            let stale = tab.run(&json!({"action":{"type":"click","ref":"e_stale"}}), &owners).await;
            assert_eq!(stale["code"], "stale_ref");
            let picker = tab.run(&json!({"action":{"type":"click","ref":"e_file"}}), &owners).await;
            assert_eq!(picker["code"], "operation_failed");
            assert_eq!(picker["message"], "The native file picker is not available in the CodeNomad browser. Attach the file manually in the preview.");

            // Unhonored option -> unsupported
            let right_click = tab.run(&json!({"action":{"type":"click","ref":"e1","button":"right"}}), &owners).await;
            assert_eq!(right_click["code"], "unsupported");
            assert!(right_click["message"].as_str().unwrap().contains("click({tabID, ref})"));
            let interactive = tab.run(&json!({"action":{"type":"snapshot","interactive":true}}), &owners).await;
            assert_eq!(interactive["code"], "unsupported");
            assert!(interactive["message"].as_str().unwrap().contains("Use snapshot({tabID})"));
            let bad_focus = tab.run(&json!({"action":{"type":"tabs.open","url":"https://example.test/","focus":"no"}}), &owners).await;
            assert_eq!(bad_focus["code"], "operation_failed");
            for action in [
                json!({"type":"preview","path":"index.html"}),
                json!({"type":"navigate.path","tabID":"tab_fixture","path":"index.html"}),
            ] {
                let path = tab.run(&json!({"action":action}), &owners).await;
                assert_eq!(path["code"], "preview_unavailable");
                assert!(path["message"].as_str().unwrap().contains("Pass a credential-free HTTP(S) URL"));
            }
            let close = tab.run(&json!({"action":{"type":"tabs.close"}}), &owners).await;
            assert_eq!(close["code"], "unsupported");
            assert_eq!(close["message"], "browser.tabs.close is not available in the CodeNomad browser. Use the preview's own close control.");

            // Wait conditions: url, load, text, condition_unmet
            assert_eq!(tab.run(&json!({"action":{"type":"wait","condition":"load","timeoutMs":50}}), &owners).await["type"], "success");
            assert_eq!(tab.run(&json!({"action":{"type":"wait","condition":"url","url":"**/start","timeoutMs":50}}), &owners).await["type"], "success");
            assert_eq!(tab.run(&json!({"action":{"type":"wait","condition":"text","text":"ready","timeoutMs":50}}), &owners).await["type"], "success");
            let unmet = tab.run(&json!({"action":{"type":"wait","condition":"text","text":"missing","timeoutMs":50}}), &owners).await;
            assert_eq!(unmet["code"], "condition_unmet");

            // Console & Network diagnostics
            let cons = tab.run(&json!({"action":{"type":"console","level":"warning","limit":10}}), &owners).await;
            assert_eq!(cons["type"], "success");
            assert_eq!(cons["result"]["value"]["messages"][0]["text"], "heads up");

            let net = tab.run(&json!({"action":{"type":"network.list","urlContains":"/api/"}}), &owners).await;
            assert_eq!(net["type"], "success");
            let req_id = net["result"]["value"]["requests"][0]["id"].as_str().unwrap().to_owned();
            let detail = tab.run(&json!({"action":{"type":"network.get","id":req_id,"includeResponseBody":true}}), &owners).await;
            assert_eq!(detail["type"], "success");
            assert_eq!(detail["result"]["value"]["responseBody"]["text"], "{\"ok\":true}");

            // Click following a link (#1762) succeeds and returns updated tab URL
            let followed = tab.run(&json!({"action":{"type":"click","ref":"e_link"}}), &owners).await;
            assert_eq!(followed["type"], "success");
            assert_eq!(followed["result"]["value"]["url"], "https://example.test/next");
            assert!(!tab.retains(script_claim));
            assert_eq!(tab.run(&script, &owners).await["code"], "document_changed");

            // Stale generation fails with document_changed
            let wrong_gen = tab.run(&json!({"action":{"type":"hover","ref":"e1"},"generation":1}), &owners).await;
            assert_eq!(wrong_gen["code"], "document_changed");
        },
    )
    .await;
}

#[test]
fn key_refusal_blocks_mod_insert_and_clipboard_chords() {
    for refused in [
        "Mod+Insert",
        "Control+Insert",
        "Ctrl+Insert",
        "Shift+Insert",
        "Mod+C",
        "Control+V",
        "Meta+X",
        "Shift+Delete",
        "Shift+F10",
        "ContextMenu",
    ] {
        assert!(tab::key_refusal(refused).is_some(), "expected {refused} to be refused");
    }
    for allowed in ["Enter", "Insert", "Mod+K", "Shift+Tab", "ArrowDown"] {
        assert!(tab::key_refusal(allowed).is_none(), "expected {allowed} to be allowed");
    }
}

#[tokio::test]
async fn same_url_open_and_navigate_advance_generation_and_missing_params_fail_operation() {
    let checked = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let checked_flag = checked.clone();
    crate::host::native_parent::tests::REQUEST
        .scope(
            Box::new(move |method, params| {
                if method == "browser.probe" {
                    return Ok(json!({
                        "available": true,
                        "target": "witness:1",
                        "registration": "guest",
                        "loading": false,
                        "url": "https://example.test/same",
                        "title": "Same"
                    }));
                }
                let cmd = &params["command"];
                match cmd["action"].as_str().unwrap_or("") {
                    "open" | "navigate" => Ok(json!({
                        "url": "https://example.test/same",
                        "registration": "guest",
                        "target": "witness:1"
                    })),
                    "snapshot" => {
                        let attr = if checked_flag.load(Ordering::Relaxed) { "checked" } else { "unchecked" };
                        Ok(json!({ "snapshot": format!("- checkbox \"Agree\" [e_box] {attr}"), "url": "https://example.test/same" }))
                    }
                    "checked" => {
                        Ok(json!({ "checked": checked_flag.load(Ordering::Relaxed), "url": "https://example.test/same" }))
                    }
                    "click" => {
                        checked_flag.fetch_xor(true, Ordering::Relaxed);
                        Ok(json!({ "url": "https://example.test/same" }))
                    }
                    other => Err(format!("unexpected test action {other}")),
                }
            }),
            async {
                let holds = Holds::default();
                holds.registry.lock().unwrap().put(Uuid::new_v4(), target("verified", "ses_test"), Instant::now(), false).unwrap();
                let mut tab = tab::Tab::new("ses_test", &holds);
                let owners = ["verified".into()];

                let first = tab.run(&json!({"action":{"type":"tabs.open","url":"https://example.test/same"}}), &owners).await;
                assert_eq!(first["type"], "success");
                let gen1 = first["result"]["value"]["generation"].as_u64().unwrap();

                // Re-opening the same URL must still advance generation.
                let second = tab.run(&json!({"action":{"type":"tabs.open","url":"https://example.test/same"}}), &owners).await;
                assert_eq!(second["type"], "success");
                let gen2 = second["result"]["value"]["generation"].as_u64().unwrap();
                assert!(gen2 > gen1, "expected same-URL tabs.open to advance generation: {gen1} -> {gen2}");

                // Same-URL navigate must also advance generation.
                let third = tab.run(&json!({"action":{"type":"navigate","url":"https://example.test/same"}}), &owners).await;
                assert_eq!(third["type"], "success");
                let gen3 = third["result"]["value"]["generation"].as_u64().unwrap();
                assert!(gen3 > gen2, "expected same-URL navigate to advance generation: {gen2} -> {gen3}");

                // Missing `checked` defaults to false (unchecking the currently checked box).
                let unchecked = tab.run(&json!({"action":{"type":"check","ref":"e_box"}}), &owners).await;
                assert_eq!(unchecked["type"], "success");
                assert!(!checked.load(Ordering::Relaxed));

                // Missing required parameters return operation_failed (not unsupported).
                for invalid in [
                    json!({"type":"click"}),
                    json!({"type":"hover"}),
                    json!({"type":"fill","ref":"e1"}),
                    json!({"type":"select","ref":"e1"}),
                    json!({"type":"drag","from":"e1"}),
                    json!({"type":"find"}),
                ] {
                    let res = tab.run(&json!({"action": invalid}), &owners).await;
                    assert_eq!(res["code"], "operation_failed", "expected operation_failed for {invalid}: {res}");
                }
            },
        )
        .await;
}

#[tokio::test]
async fn switching_preview_processes_reads_the_new_console_from_its_own_cursor() {
    let second = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let showing_second = second.clone();
    let host = move |method: &str, params: &Value| {
        let registration = if showing_second.load(Ordering::Relaxed) { "second" } else { "first" };
        if method == "browser.probe" || matches!(params["command"]["action"].as_str(), Some("navigate" | "open")) {
            return Ok(json!({"available":true, "registration":registration, "target":format!("{registration}:1")}));
        }
        assert_eq!(params["command"]["action"], "diagnostics");
        let after = params["command"]["after"].as_u64().unwrap();
        // Each desktop process starts numbering WebViews and their epochs independently.
        let events = if after == 0 {
            vec![json!({"method":"Log.entryAdded","params":{"entry":{"level":"info","text":registration}}})]
        } else {
            Vec::new()
        };
        Ok(json!({"epoch":"1:2","events":events,"next":after.max(1),"more":false}))
    };
    crate::host::native_parent::tests::REQUEST
        .scope(Box::new(host), async {
            let holds = Holds::default();
            holds.registry.lock().unwrap().put(Uuid::new_v4(), target("w", "s"), Instant::now(), false).unwrap();
            let mut tab = tab::Tab::new("s", &holds);
            let owners = ["w".into()];
            let console = json!({"action":{"type":"console"}});
            let first = tab.run(&console, &owners).await;
            assert_eq!(first["result"]["value"]["messages"][0]["text"], "first");
            second.store(true, Ordering::Relaxed);
            let next = tab.run(&console, &owners).await;
            let value = &next["result"]["value"];
            assert_ne!(first["result"]["value"]["tab"]["id"], value["tab"]["id"]);
            assert_eq!(value["messages"][0]["text"], "second");
            assert_eq!(value["messages"].as_array().unwrap().len(), 1);

            // Same source and epoch: navigation keeps the entry; opening clears it without replay.
            let navigate = json!({"action":{"type":"navigate","url":"https://example.test/next"}});
            assert_eq!(tab.run(&navigate, &owners).await["type"], "success");
            let navigated = tab.run(&console, &owners).await;
            assert_eq!(navigated["result"]["value"]["messages"], value["messages"]);
            let open = json!({"action":{"type":"tabs.open","url":"https://example.test/new"}});
            assert_eq!(tab.run(&open, &owners).await["type"], "success");
            assert_eq!(tab.run(&console, &owners).await["result"]["value"]["messages"], json!([]));
        })
        .await;
}

#[tokio::test]
async fn child_windows_and_site_popups_route_by_tab_id_without_parent_fallback() {
    #[derive(Clone)]
    struct Child {
        reg: String,
        rev: u64,
        url: String,
    }
    struct MockHost {
        has_primary: bool,
        proxied: bool,
        primary_reg: String,
        primary_rev: u64,
        primary_url: String,
        children: Vec<Child>,
        commands: Vec<(Option<String>, Value)>,
    }

    let primary_reg = Uuid::new_v4().to_string();
    let state = Arc::new(Mutex::new(MockHost {
        has_primary: false,
        proxied: false,
        primary_reg: primary_reg.clone(),
        primary_rev: 1,
        primary_url: String::new(),
        children: Vec::new(),
        commands: Vec::new(),
    }));
    let host_state = state.clone();

    crate::host::native_parent::tests::REQUEST
        .scope(
            Box::new(move |method, params| {
                let mut host = host_state.lock().unwrap();
                if method == "browser.probe" {
                    if !host.has_primary {
                        return Ok(json!({"owns": true, "hasPreview": false, "available": false}));
                    }
                    let popups: Vec<Value> = host
                        .children
                        .iter()
                        .map(|c| {
                            json!({
                                "available": true,
                                "proxied": false,
                                "registration": c.reg,
                                "target": format!("{}:{}", c.reg, c.rev),
                                "url": c.url,
                                "title": c.url,
                                "loading": false,
                                "canGoBack": false,
                                "canGoForward": false,
                                "fileUpload": true
                            })
                        })
                        .collect();
                    return Ok(json!({
                        "owns": true,
                        "hasPreview": true,
                        "available": true,
                        "proxied": host.proxied,
                        "popupCapable": !host.proxied,
                        "registration": host.primary_reg,
                        "target": format!("{}:{}", host.primary_reg, host.primary_rev),
                        "url": host.primary_url,
                        "title": host.primary_url,
                        "loading": false,
                        "canGoBack": false,
                        "canGoForward": false,
                        "fileUpload": true,
                        "popups": popups
                    }));
                }
                let cmd = params["command"].clone();
                let target = params["target"].as_str().map(str::to_owned);
                host.commands.push((target.clone(), cmd.clone()));
                match cmd["action"].as_str().unwrap_or("") {
                    "open" => {
                        host.has_primary = true;
                        host.primary_rev += 1;
                        host.primary_url = cmd["url"].as_str().unwrap().to_owned();
                        Ok(json!({
                            "url": host.primary_url,
                            "registration": host.primary_reg,
                            "target": format!("{}:{}", host.primary_reg, host.primary_rev)
                        }))
                    }
                    "popup" => {
                        let reg = Uuid::new_v4().to_string();
                        let url = cmd["url"].as_str().unwrap().to_owned();
                        host.children.push(Child { reg: reg.clone(), rev: 1, url: url.clone() });
                        Ok(json!({
                            "url": url,
                            "registration": reg,
                            "target": format!("{reg}:1")
                        }))
                    }
                    "navigate" => {
                        let url = cmd["url"].as_str().unwrap().to_owned();
                        let target_reg = target.as_deref().and_then(|t| t.split_once(':')).map(|(r, _)| r);
                        if let Some(child) = host.children.iter_mut().find(|c| Some(c.reg.as_str()) == target_reg) {
                            child.rev += 1;
                            child.url = url.clone();
                            Ok(json!({
                                "url": child.url,
                                "registration": child.reg,
                                "target": format!("{}:{}", child.reg, child.rev)
                            }))
                        } else {
                            host.primary_rev += 1;
                            host.primary_url = url.clone();
                            Ok(json!({
                                "url": host.primary_url,
                                "registration": host.primary_reg,
                                "target": format!("{}:{}", host.primary_reg, host.primary_rev)
                            }))
                        }
                    }
                    "focus-popup" => Ok(json!({})),
                    "close-popup" => {
                        let target_reg = target.as_deref().and_then(|t| t.split_once(':')).map(|(r, _)| r);
                        host.children.retain(|c| Some(c.reg.as_str()) != target_reg);
                        Ok(json!({}))
                    }
                    "snapshot" => {
                        let target_reg = target.as_deref().and_then(|t| t.split_once(':')).map(|(r, _)| r);
                        let url = host
                            .children
                            .iter()
                            .find(|c| Some(c.reg.as_str()) == target_reg)
                            .map_or(host.primary_url.as_str(), |c| c.url.as_str());
                        Ok(json!({ "snapshot": format!("document {url}"), "url": url }))
                    }
                    other => Err(format!("unexpected test action {other}")),
                }
            }),
            async {
                let holds = Holds::default();
                holds
                    .registry
                    .lock()
                    .unwrap()
                    .put(Uuid::new_v4(), target("verified", "ses_child"), Instant::now(), false)
                    .unwrap();
                let mut tab = tab::Tab::new("ses_child", &holds);
                let owners = ["verified".into()];

                // 1) First tabs.open opens primary preview.
                let first = tab.run(&json!({"action":{"type":"tabs.open","url":"https://a.test/"}}), &owners).await;
                assert_eq!(first["type"], "success");
                let tab_a = first["result"]["value"]["id"].as_str().unwrap().to_owned();
                let gen_a = first["result"]["value"]["generation"].as_u64().unwrap();

                // 2) Second tabs.open (without focus: false) opens independent child window and focuses it.
                let second = tab.run(&json!({"action":{"type":"tabs.open","url":"https://b.test/"}}), &owners).await;
                assert_eq!(second["type"], "success");
                let tab_b = second["result"]["value"]["id"].as_str().unwrap().to_owned();
                let gen_b = second["result"]["value"]["generation"].as_u64().unwrap();
                assert_ne!(tab_a, tab_b);
                assert_eq!(tab.state()["focusedTabID"], tab_b);

                // 3) Third tabs.open with focus: false opens another child window without changing focus.
                let third = tab
                    .run(&json!({"action":{"type":"tabs.open","url":"https://c.test/","focus":false}}), &owners)
                    .await;
                assert_eq!(third["type"], "success");
                let tab_c = third["result"]["value"]["id"].as_str().unwrap().to_owned();
                assert_ne!(tab_c, tab_a);
                assert_ne!(tab_c, tab_b);
                assert_eq!(tab.state()["focusedTabID"], tab_b);

                // 4) Navigate on child B updates only B; primary A keeps its id and generation.
                let nav_b = tab
                    .run(&json!({"action":{"type":"navigate","tabID":tab_b,"url":"https://b.test/step2"}}), &owners)
                    .await;
                assert_eq!(nav_b["type"], "success");
                assert_eq!(nav_b["result"]["value"]["id"], tab_b);
                assert!(nav_b["result"]["value"]["generation"].as_u64().unwrap() > gen_b);
                let listed = tab.run(&json!({"action":{"type":"tabs.list"}}), &owners).await;
                assert_eq!(listed["result"]["value"]["tabs"].as_array().unwrap().len(), 3);
                assert_eq!(listed["result"]["value"]["tabs"][0]["id"], tab_a);
                assert_eq!(listed["result"]["value"]["tabs"][0]["generation"], gen_a);

                // 5) Site-initiated popup discovered via probe gets its own tabID, can be focused and closed.
                let site_reg = Uuid::new_v4().to_string();
                state.lock().unwrap().children.push(Child {
                    reg: site_reg,
                    rev: 1,
                    url: "https://oauth.test/picker".into(),
                });
                let listed = tab.run(&json!({"action":{"type":"tabs.list"}}), &owners).await;
                let tabs = listed["result"]["value"]["tabs"].as_array().unwrap();
                assert_eq!(tabs.len(), 4);
                let site_tab = tabs.iter().find(|t| t["url"] == "https://oauth.test/picker").unwrap()["id"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                let snap = tab.run(&json!({"action":{"type":"snapshot","tabID":site_tab}}), &owners).await;
                assert_eq!(snap["type"], "success");
                assert!(snap["result"]["value"]["content"].as_str().unwrap().contains("oauth.test/picker"));
                let focused = tab.run(&json!({"action":{"type":"tabs.focus","tabID":site_tab}}), &owners).await;
                assert_eq!(focused["type"], "success");
                assert_eq!(tab.state()["focusedTabID"], site_tab);

                // 6) Closing child removes it from State and stale tabID never falls back to parent.
                let closed = tab.run(&json!({"action":{"type":"tabs.close","tabID":site_tab}}), &owners).await;
                assert_eq!(closed["type"], "success");
                assert_eq!(closed["result"]["value"]["tabs"].as_array().unwrap().len(), 3);
                assert_eq!(closed["result"]["value"]["focusedTabID"], tab_a);
                for stale_action in [
                    json!({"type":"snapshot","tabID":site_tab}),
                    json!({"type":"navigate","tabID":site_tab,"url":"https://evil.test/"}),
                    json!({"type":"tabs.focus","tabID":site_tab}),
                    json!({"type":"tabs.close","tabID":site_tab}),
                ] {
                    let res = tab.run(&json!({"action": stale_action}), &owners).await;
                    assert_eq!(res["code"], "operation_failed", "stale tabID must fail: {res}");
                }

                // 7) tabs.close on primary remains unsupported.
                let close_primary = tab.run(&json!({"action":{"type":"tabs.close","tabID":tab_a}}), &owners).await;
                assert_eq!(close_primary["code"], "unsupported");

                // 8) Proxied previews never expose child windows.
                state.lock().unwrap().proxied = true;
                let proxied = tab.run(&json!({"action":{"type":"tabs.list"}}), &owners).await;
                assert_eq!(proxied["result"]["value"]["tabs"].as_array().unwrap().len(), 1);
            },
        )
        .await;

    let host = state.lock().unwrap();
    assert!(host.commands.iter().any(|(_, c)| c["action"] == "popup" && c["focus"] == true));
    assert!(host.commands.iter().any(|(_, c)| c["action"] == "popup" && c["focus"] == false));
}
