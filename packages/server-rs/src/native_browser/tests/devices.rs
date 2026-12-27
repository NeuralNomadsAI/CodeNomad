//! A PC and a phone attached to the developer channel: `codenomad.inspect` reaches the PC alone,
//! `codenomad.preview` both.
use super::super::*;
use super::{app, target};
use axum::routing::{get, post};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::{net::TcpListener, sync::mpsc, task::JoinHandle};

const SESSION: &str = "ses_devices";

type Asked = Arc<Mutex<Vec<String>>>;

/// A window polling the developer channel with `address`'s query, answering each request with `host`.
fn attach(
    channel: &str,
    query: &str,
    asked: &Asked,
    host: impl Fn(&str, &Value) -> Value + Send + 'static,
) -> JoinHandle<()> {
    let (channel, address, asked) = (channel.to_owned(), format!("{channel}?{query}"), asked.clone());
    tokio::spawn(async move {
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        loop {
            let polled = http.get(&address).send().await.unwrap();
            if polled.status() == Status::NO_CONTENT {
                continue;
            }
            assert_eq!(polled.status(), Status::OK);
            let request: Value = polled.json().await.unwrap();
            let method = request["method"].as_str().unwrap();
            if method != "ping" {
                asked.lock().unwrap().push(method.to_owned());
            }
            let reply = json!({"type":"ok", "value":host(method, &request["params"])});
            let id = request["id"].as_str().unwrap();
            http.post(format!("{channel}/{id}/reply")).json(&reply).send().await.unwrap();
        }
    })
}

fn tabs(run: &str, instance: &str, host: &str, workspace: &str) -> Value {
    json!({"runId":run, "windowInstance":instance, "focused":true, "host":host,
        "tabs":[{"tab":"tab-0", "workspace":workspace, "active":true, "hasPreview":false}]})
}

#[tokio::test]
async fn a_phone_is_a_preview_target_and_never_an_inspected_window() {
    let daemon = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let daemon_addr = daemon.local_addr().unwrap();
    let dir = crate::shared::test_dir("browser-devices");
    let root = dunce::canonicalize(&dir).unwrap();
    let app = app(&root, 0, daemon_addr);
    let workspace = crate::Workspace {
        id: Uuid::new_v4(),
        request_id: None,
        path: root.clone(),
        name: None,
        status: "running",
        proxy_path: String::new(),
        binary_id: Default::default(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({"directory":root}),
        temporary: None,
    };
    let workspace_id = workspace.id.to_string();
    app.inner.lock().unwrap().workspaces.push(workspace);
    let (attaches, mut attached) = mpsc::unbounded_channel::<Value>();
    let opencode = Router::new()
        .route("/api/info", get(|| async { Json(json!({"version":crate::opencode::admission::MINIMUM_VERSION})) }))
        .route(
            "/api/session/ses_devices",
            get(move || {
                let record = json!({"data":{"id":SESSION,"location":{"directory":root}}});
                async move { Json(record) }
            }),
        )
        .route(
            "/api/rpc/experimental.browser/{method}",
            post(move |Path(method): Path<String>, Json(body): Json<Value>| {
                let attaches = attaches.clone();
                async move {
                    if method == "attach" {
                        attaches.send(body["input"].clone()).unwrap();
                        std::future::pending::<()>().await;
                    }
                    Json(json!({}))
                }
            }),
        );
    let daemon = tokio::spawn(async move { axum::serve(daemon, opencode).await.unwrap() });
    let endpoint = app.native.endpoint().unwrap();
    let _source = app.native_browser.event_source(endpoint.clone());
    let attachment = tokio::spawn({
        let app = app.clone();
        async move {
            let input = attached.recv().await.unwrap();
            let event = json!({"type":"attached", "connectionID":input["connectionID"]});
            app.native_browser.control(&endpoint, &event);
        }
    });

    // The developer channel, as the remote gate admits a paired device.
    let paired = crate::auth_types::Channel {
        origin: String::new(),
        origins: Arc::new([]),
        ingress: true,
        socket: CancellationToken::new(),
        principal: Default::default(),
    };
    let router = crate::automation::developer_routes()
        .layer(Extension(paired))
        .layer(Extension(crate::auth_types::Principal(CancellationToken::new())))
        .with_state(app.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let channel = format!("http://{}/api/native-developer/channel", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let settled = async |windows: usize| {
        tokio::time::timeout(Duration::from_secs(8), async {
            while app.automation_pins.ask_windows("ping", json!({}), Duration::from_secs(2)).await.len() < windows {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the windows attach");
    };

    // A phone alone gives a standalone server its preview tools.
    assert!(!crate::automation::preview_available(&app));
    let (phone_asked, view) = (Asked::default(), Arc::new(Mutex::new(None)));
    let phone = attach(&channel, "window=phone&computer=Pixel", &phone_asked, {
        let (app, view) = (app.clone(), view.clone());
        move |method, params| match method {
            "developer.targets" => json!({"status":"ok", "windows":[]}),
            "preview.targets" => tabs("phone", "phone-1", "Pixel", params["workspaces"][0].as_str().unwrap()),
            "preview.hold" => {
                // The application takes a view of the conversation for the asked tab.
                let id = Uuid::new_v4();
                let desktop = Desktop {
                    window_instance: params["windowInstance"].as_str().map(str::to_owned),
                    computer: Some("Pixel".into()),
                    tab: params["tab"].as_str().map(str::to_owned),
                };
                let asked = target(params["workspace"].as_str().unwrap(), SESSION);
                app.native_browser.acquire(&app, id, Target { desktop, local: false, ..asked }).unwrap();
                let page = app.native_browser.channel(id).unwrap();
                *view.lock().unwrap() = Some(id);
                tokio::spawn(async move {
                    let shown = AtomicBool::new(false);
                    page.serve(move |method, _| {
                        if method == "browser.execute" {
                            shown.store(true, Ordering::Release);
                            return Ok(json!({"url":"https://example.test/", "registration":"phone"}));
                        }
                        Ok(match shown.load(Ordering::Acquire) {
                            true => json!({"owns":true, "available":true, "target":"phone:1", "registration":"phone",
                                "url":"https://example.test/"}),
                            false => json!({"owns":true, "hasPreview":false, "available":false}),
                        })
                    })
                    .await
                });
                json!({"held":true})
            }
            _ => json!({}),
        }
    });
    settled(1).await;
    assert!(crate::automation::preview_available(&app));
    let pc_asked = Asked::default();
    let pc_workspace = workspace_id.clone();
    let pc = attach(&channel, "window=pc", &pc_asked, move |method, _| {
        let status = json!({"state":"ready", "nativeIdentity":"rune:pc", "runId":"pc",
            "windowId":"main", "windowInstance":"pc-1"});
        match method {
            "developer.targets" => json!({"status":status, "windows":[
                {"windowId":"main", "windowInstance":"pc-1", "focused":true, "title":"CodeNomad", "state":"open"},
            ]}),
            "developer.execute" => json!({"context":{"windowId":"main", "windowInstance":"pc-1"}}),
            "preview.targets" => tabs("pc", "pc-1", "DESK", &pc_workspace),
            _ => json!({}),
        }
    });
    settled(2).await;

    let cancel = CancellationToken::new();
    let inspected = crate::automation::tool_call(&app, SESSION, "inspect", &json!({"targets":true}), &cancel).await;
    let inspected: Value = serde_json::from_str(inspected.unwrap()[0]["text"].as_str().unwrap()).unwrap();
    let windows = inspected["targets"].as_array().unwrap();
    assert_eq!(windows.len(), 1, "{inspected}");
    assert_eq!(windows[0]["windowInstance"], "pc-1");

    let call = async |input: Value| explicit::call(&app, SESSION, &input, CancellationToken::new()).await;
    let listed: Value = serde_json::from_str(&call(json!({"action":"targets"})).await.unwrap()).unwrap();
    let rows = listed["targets"].as_array().unwrap();
    let (on_pc, on_phone) = (format!("pc-1/tab-0/{workspace_id}"), format!("phone-1/tab-0/{workspace_id}"));
    let row = |target: &str| rows.iter().find(|row| row["target"] == target).unwrap();
    assert_eq!(rows.len(), 2, "{listed}");
    assert_eq!(row(&on_pc)["local"], true);
    assert_eq!((&row(&on_phone)["local"], &row(&on_phone)["computer"]), (&json!(false), &json!("Pixel")));

    let open = json!({"action":"open", "target":on_phone, "url":"https://example.test/"});
    let opened: Value = serde_json::from_str(&call(open.clone()).await.unwrap()).unwrap();
    assert_eq!((&opened["target"], &opened["url"]), (&json!(on_phone), &json!("https://example.test/")));
    assert!(phone_asked.lock().unwrap().iter().any(|method| method == "preview.hold"));

    // The phone leaves: its view and its channel go, and no other window takes its place.
    phone.abort();
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let detached = http.delete(format!("{channel}?window=phone&computer=Pixel")).send().await.unwrap();
    assert_eq!(detached.status(), Status::NO_CONTENT);
    let id = view.lock().unwrap().take().unwrap();
    app.native_browser.release(id);
    let gone = call(open).await.unwrap_err();
    assert!(gone.starts_with("The chosen preview target is gone"), "{gone}");
    assert!(!pc_asked.lock().unwrap().iter().any(|method| method == "preview.hold"));

    attachment.await.unwrap();
    pc.abort();
    server.abort();
    daemon.abort();
    drop(app);
    let _ = std::fs::remove_dir_all(dir);
}
