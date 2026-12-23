//! `inspect`, `act` and `screenshot` as a tool call reaches them: the real bridge and pins, before a fake application.
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{Json, Router, extract::Request, http::StatusCode, response::IntoResponse};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{Shared, host::native_parent::tests::REQUEST};

const MAIN: &str = "rune:fixture/run/main/m1";
const SETTINGS: &str = "rune:fixture/run/settings/s1";

/// An application with two windows; `ses_shown` is on screen in the main one.
fn application(method: &str, params: &Value) -> Result<Value, String> {
    let window = if params["windowId"] == "settings" { ("settings", "s1") } else { ("main", "m1") };
    let status = json!({
        "state": "ready", "nativeIdentity": "rune:fixture", "runId": "run",
        "windowId": window.0, "windowInstance": window.1,
    });
    Ok(match method {
        "developer.targets" => json!({ "status": status, "windows": [
            { "windowId": "main", "windowInstance": "m1", "focused": false, "state": "open", "title": "CodeNomad" },
            { "windowId": "settings", "windowInstance": "s1", "focused": true, "state": "open", "title": "Settings" },
        ] }),
        "developer.status" => json!({ "status": status }),
        "developer.execute" => {
            let mut context = json!({ "windowId": window.0, "windowInstance": window.1 });
            if window.0 == "main" {
                context["sessionId"] = json!("ses_shown");
                context["instanceId"] = json!("w1");
                context["tabId"] = json!("t1");
            }
            match params["command"]["action"].as_str().unwrap() {
                "context" => json!({ "context": context }),
                "inspect" => {
                    let part = params["command"]["ref"].as_str().unwrap_or(window.0);
                    let diagnostics =
                        if window.0 == "main" { json!([{ "level": "error", "text": "boom" }]) } else { json!([]) };
                    json!({
                        "context": context, "target": { "title": "CodeNomad", "url": "codenomad://app" },
                        "snapshot": format!("- {part}"), "collapsed": u8::from(window.0 == "main"),
                        "diagnostics": diagnostics, "document": window.0,
                    })
                }
                "screenshot" => {
                    assert_eq!(params["document"], window.0, "the inspected page");
                    json!({ "image": { "data": window.0, "mime": "image/png" } })
                }
                "click" => {
                    assert_eq!(params["document"], window.0, "the inspected page");
                    assert_eq!(params["command"], json!({ "action": "click", "ref": "e1" }));
                    json!({})
                }
                "type" => json!({ "value": params["command"]["text"] }),
                "press" => json!({ "error": "Key input was sent, but the current focus could not be read" }),
                other => panic!("unexpected action {other}"),
            }
        }
        other => panic!("unexpected request {other}"),
    })
}

/// A server with one open project, and an OpenCode that has `ses_shown` and `ses_other` in it.
async fn server(base: &Path) -> Shared {
    let project = base.to_path_buf();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = Router::new().fallback(move |request: Request| {
        let project = project.clone();
        async move {
            match request.uri().path().strip_prefix("/api/session/") {
                Some(id @ ("ses_shown" | "ses_other")) => {
                    Json(json!({ "data": { "id": id, "location": { "directory": project } } })).into_response()
                }
                _ => StatusCode::NOT_FOUND.into_response(),
            }
        }
    });
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "fixture".into(),
        password: None,
        file: None,
        cookie: "cn".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: std::time::Duration::from_secs(60),
        absolute: std::time::Duration::from_secs(60),
    })
    .unwrap();
    let config = base.join("config.yaml");
    let location = crate::settings::document::Location::resolve(config.to_str().unwrap());
    let (events, _) = tokio::sync::mpsc::channel(1);
    let app = Arc::new(crate::App::new(
        auth,
        0,
        base.to_path_buf(),
        base.to_path_buf(),
        false,
        crate::settings::Settings::new(location),
        json!({}),
        crate::opencode::Native::test_connection(address),
        PathBuf::from("opencode"),
        None,
        crate::files::watch::Watches::new(events),
    ));
    app.inner.lock().unwrap().workspaces.push(crate::Workspace {
        id: uuid::Uuid::new_v4(),
        request_id: None,
        path: base.to_path_buf(),
        name: None,
        status: "ready",
        proxy_path: String::new(),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: crate::now(),
        updated_at: crate::now(),
        location: Value::Null,
        temporary: None,
    });
    app
}

/// The MCP result of a call as OpenCode makes it.
async fn call(app: &Shared, session: &str, name: &str, arguments: Value) -> Value {
    let meta = json!({ "ai.opencode/sessionID": session });
    let params = json!({ "name": name, "arguments": arguments, "_meta": meta });
    (crate::agent_tools::server(Vec::new()).call)(app.clone(), params, CancellationToken::new()).await
}

fn words(result: &Value) -> &str {
    result["content"][0]["text"].as_str().unwrap()
}

#[tokio::test]
async fn a_conversation_inspects_and_captures_the_window_it_chose() {
    let base = std::env::temp_dir().join(format!("cn-automation-tools-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).unwrap();
    let base = std::fs::canonicalize(&base).unwrap();
    REQUEST
        .scope(Box::new(application), async {
            let app = server(&base).await;
            let early = call(&app, "ses_shown", "screenshot", json!({})).await;
            assert_eq!(early["isError"], true);
            assert_eq!(
                words(&early),
                "inspect-required: Run codenomad.inspect before acting on or restarting CodeNomad"
            );

            // Shown in the main window, although the other one has the focus.
            let inspected = call(&app, "ses_shown", "inspect", json!({ "ref": "" })).await;
            // This server's own recent errors, those of other tests included, can follow.
            let expected = "CodeNomad window main · tab t1 · workspace w1 · conversation ses_shown\n\
                 CodeNomad — codenomad://app\n\n- main\n\n\
                 A line ending in (+N hidden) collapses that element: inspect its ref to expand it. (+N more) stands \
                 for omitted siblings: inspect their parent's ref, or use query to find them.\n\n\
                 Runtime diagnostics:\n- error: boom";
            assert!(words(&inspected).starts_with(expected), "{inspected}");
            let part = call(&app, "ses_shown", "inspect", json!({ "ref": "e1" })).await;
            assert!(words(&part).contains("\n- e1\n"), "{part}");
            let clicked = call(&app, "ses_shown", "act", json!({ "action": "click", "ref": "e1" })).await;
            assert_eq!(clicked["content"], json!([{ "type": "text", "text": " {}" }]));
            let typed = call(&app, "ses_shown", "act", json!({ "action": "type", "ref": "e1", "text": "a" })).await;
            assert_eq!(words(&typed), " {\n  \"value\": \"a\"\n}");
            let failed = call(&app, "ses_shown", "act", json!({ "action": "press", "key": "Enter" })).await;
            assert_eq!(words(&failed), "Key input was sent, but the current focus could not be read");
            let invalid = call(&app, "ses_shown", "act", json!({ "action": "click" })).await;
            assert_eq!(words(&invalid), "click requires ref: a ref from the latest inspection");
            let shot = call(&app, "ses_shown", "screenshot", json!({})).await;
            assert_eq!(
                shot["content"],
                json!([
                    { "type": "text", "text": "Captured the connected CodeNomad build." },
                    { "type": "image", "data": "main", "mimeType": "image/png" },
                ])
            );

            let listed = call(&app, "ses_shown", "inspect", json!({ "targets": true })).await;
            let row = |target: &str, focused: bool, rest: &str, title: &str, id: &str, instance: &str| {
                format!(
                    "    {{\n      \"target\": \"{target}\",\n      \"focused\": {focused},\n{rest}      \
                     \"state\": \"open\",\n{}      \"title\": \"{title}\",\n      \"windowId\": \"{id}\",\n      \
                     \"windowInstance\": \"{instance}\"\n    }}",
                    if id == "main" { "      \"tabId\": \"t1\",\n" } else { "" }
                )
            };
            let main = row(MAIN, false, "      \"session\": \"visible\",\n", "CodeNomad", "main", "m1");
            let settings = row(SETTINGS, true, "      \"session\": \"elsewhere\",\n", "Settings", "settings", "s1");
            // The space keeps it a text for a script.
            assert_eq!(words(&listed), format!(" {{\n  \"targets\": [\n{main},\n{settings}\n  ]\n}}"));

            let chosen = call(&app, "ses_shown", "inspect", json!({ "target": SETTINGS })).await;
            let settings_window = "CodeNomad window settings · workspace none · conversation none\n\
                                   CodeNomad — codenomad://app\n\n- settings";
            assert!(words(&chosen).starts_with(settings_window), "{chosen}");
            // Kept by the next inspection and by the capture, and only for this conversation.
            let again = call(&app, "ses_shown", "inspect", json!({})).await;
            assert!(words(&again).starts_with(settings_window), "{again}");
            let shot = call(&app, "ses_shown", "screenshot", json!({})).await;
            assert_eq!(shot["content"][1]["data"], "settings");
            let other = call(&app, "ses_other", "screenshot", json!({})).await;
            assert!(words(&other).starts_with("inspect-required: "), "{other}");
            let blind = call(&app, "ses_other", "act", json!({ "action": "click", "ref": "e1" })).await;
            assert!(words(&blind).starts_with("inspect-required: "), "{blind}");

            let gone = call(&app, "ses_shown", "inspect", json!({ "target": "rune:fixture/run/closed/c1" })).await;
            assert_eq!(words(&gone), "target-gone: The selected window is unavailable; list the targets again");
            let both = json!({ "target": MAIN, "ref": "e1" });
            let refused = call(&app, "ses_shown", "inspect", both).await;
            assert_eq!(words(&refused), "List targets or inspect a window; use a ref only in the inspected window");
            // A conversation this server does not have has no window.
            let foreign = call(&app, "ses_foreign", "inspect", json!({})).await;
            assert_eq!(words(&foreign), "no-window: No ready CodeNomad window for this session");
            let none = call(&app, "ses_foreign", "inspect", json!({ "targets": true })).await;
            assert_eq!(words(&none), " {\n  \"targets\": []\n}");
        })
        .await;
    std::fs::remove_dir_all(&base).unwrap();
}

#[tokio::test]
async fn a_cancelled_choice_is_forgotten_and_the_oldest_inspections_too() {
    let selections = super::Selections::default();
    let cancelled = async {
        let _choice = selections.choose("ses_cancelled");
        std::future::pending::<()>().await;
    };
    assert!(tokio::time::timeout(std::time::Duration::ZERO, cancelled).await.is_err());
    assert!(selections.lock().choosing.is_empty());

    let target = super::Target::parse(&json!(MAIN)).unwrap();
    for n in 0..=super::SESSIONS {
        let session = format!("ses_{n}");
        let inspected = super::Inspected { target: target.clone(), pin: None };
        assert!(selections.choose(&session).publish(inspected));
    }
    assert!(selections.get("ses_0").is_none(), "the oldest");
    assert!(selections.get("ses_1").is_some());
    assert_eq!(selections.lock().inspected.len(), super::SESSIONS);
}

#[test]
fn the_definitions_are_those_the_plugin_registers() {
    let definitions = super::definitions();
    assert_eq!(definitions["inspect"]["name"], "inspect");
    assert_eq!(definitions["act"]["inputSchema"]["required"], json!(["action"]));
    assert_eq!(definitions["screenshot"]["inputSchema"]["additionalProperties"], false);
}
