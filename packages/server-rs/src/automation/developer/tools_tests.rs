//! `inspect`, `act` (restart included) and `screenshot` as a tool call reaches them: the real bridge and pins, before a fake application.
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use axum::{Json, Router, extract::Request, http::StatusCode, response::IntoResponse};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{Shared, host::native_parent::tests::REQUEST};

const MAIN: &str = "rune:fixture/run/main/m1";
const SETTINGS: &str = "rune:fixture/run/settings/s1";

/// An application with two windows; `ses_shown` is on screen in the main one. The status of a window echoes the run
/// and incarnation asked for, and a relaunch names each after the previous one.
fn application(method: &str, params: &Value) -> Result<Value, String> {
    let id = if params["windowId"] == "settings" { "settings" } else { "main" };
    let run = params["runId"].as_str().unwrap_or("run");
    let instance = params["windowInstance"].as_str().unwrap_or(if id == "settings" { "s1" } else { "m1" });
    let window = (id, instance);
    let status = json!({
        "state": "ready", "nativeIdentity": "rune:fixture", "runId": run,
        "windowId": window.0, "windowInstance": window.1,
    });
    Ok(match method {
        "developer.targets" => json!({ "status": status, "windows": [
            { "windowId": "main", "windowInstance": "m1", "focused": false, "state": "open", "title": "CodeNomad" },
            { "windowId": "settings", "windowInstance": "s1", "focused": true, "state": "open", "title": "Settings" },
        ] }),
        "developer.status" => json!({ "status": status }),
        "developer.restartScope" => params.clone(),
        "developer.reconnect" => json!({ "logs": [], "status": {
            "state": "ready", "nativeIdentity": "rune:fixture", "runId": format!("{run}+"),
            "windowId": window.0, "windowInstance": format!("{instance}+"), "restartId": params["restartId"],
        } }),
        "developer.execute" => {
            let mut context = json!({ "windowId": window.0, "windowInstance": window.1 });
            if window.0 == "main" {
                context["sessionId"] = json!("ses_shown");
                context["instanceId"] = json!("w1");
                context["tabId"] = json!("t1");
            }
            match params["command"]["action"].as_str().unwrap() {
                "context" => json!({ "context": context, "document": window.0 }),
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
    let base = crate::fs_util::paths::canonicalize(&base).unwrap();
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
                     \"windowInstance\": \"{instance}\"{}\n    }}",
                    if id == "main" { "      \"tabId\": \"t1\",\n" } else { "" },
                    if id == "main" { ",\n      \"workspaceId\": \"w1\"" } else { "" }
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
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn a_message_from_another_tab_drops_the_inspection() {
    let base = std::env::temp_dir().join(format!("cn-automation-last-tab-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).unwrap();
    let base = crate::fs_util::paths::canonicalize(&base).unwrap();
    REQUEST
        .scope(Box::new(application), async {
            let app = server(&base).await;
            let wrote_from = |tab: &str| crate::last_tab::note(&app, "ses_shown", tab);
            wrote_from("w1");
            call(&app, "ses_shown", "inspect", json!({})).await;
            wrote_from("w1");
            let shot = call(&app, "ses_shown", "screenshot", json!({})).await;
            assert_eq!(shot["content"][1]["data"], "main");

            wrote_from("w2");
            let blind = call(&app, "ses_shown", "act", json!({ "action": "click", "ref": "e1" })).await;
            assert!(words(&blind).starts_with("inspect-required: "), "{blind}");
        })
        .await;
    let _ = std::fs::remove_dir_all(&base);
}

const SHOWN: &str = "ses_shown";
const UNCONFIRMED: &str = "CodeNomad restarted; the original inspection was not restored. Inspect again.";

#[tokio::test]
async fn a_restart_ends_on_the_successor_of_the_inspected_window_or_says_why_not() {
    let base = std::env::temp_dir().join(format!("cn-automation-restart-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).unwrap();
    let base = crate::fs_util::paths::canonicalize(&base).unwrap();
    let state = Arc::new(Mutex::new("ready"));
    let relaunched = state.clone();
    let polled = Arc::new(tokio::sync::Notify::new());
    let asked = polled.clone();
    let host = move |method: &str, params: &Value| {
        let mut answer = application(method, params)?;
        if method == "developer.reconnect" {
            let state = *relaunched.lock().unwrap();
            answer["status"]["state"] = json!(state);
            if state == "starting" {
                asked.notify_one();
            }
        }
        Ok(answer)
    };
    REQUEST
        .scope(Box::new(host), async {
            let app = server(&base).await;
            let restart = json!({ "action": "restart" });
            let blind = call(&app, SHOWN, "act", restart.clone()).await;
            assert_eq!(words(&blind), "inspect-required: Run codenomad.inspect before restarting CodeNomad");

            // Refused: the window is kept, without its receipt.
            call(&app, SHOWN, "inspect", json!({ "target": SETTINGS })).await;
            let refused = call(&app, SHOWN, "act", restart.clone()).await;
            assert_eq!(words(&refused), "Select the main Rune window before restarting CodeNomad");
            let shot = call(&app, SHOWN, "screenshot", json!({})).await;
            assert!(words(&shot).starts_with("inspect-required: The backend did not return"), "{shot}");

            call(&app, SHOWN, "inspect", json!({ "target": MAIN })).await;
            let restarted = call(&app, SHOWN, "act", restart.clone()).await;
            assert!(words(&restarted).starts_with("CodeNomad window main · tab t1"), "{restarted}");
            let successor = app.automation_selections.get(SHOWN).unwrap();
            assert_eq!(successor.target.selector(), "rune:fixture/run+/main/m1+");
            let shot = call(&app, SHOWN, "screenshot", json!({})).await;
            assert_eq!(shot["content"][1]["data"], "main");

            *state.lock().unwrap() = "missing";
            let missing = call(&app, SHOWN, "act", restart.clone()).await;
            assert_eq!(words(&missing), "CodeNomad restarted, but the inspected window was not restored.");
            let after = call(&app, SHOWN, "screenshot", json!({})).await;
            assert!(words(&after).starts_with("inspect-required: Run codenomad.inspect before acting"), "{after}");

            // A newer inspection while the successor starts takes the conversation.
            *state.lock().unwrap() = "starting";
            let app = server(&base).await;
            call(&app, SHOWN, "inspect", json!({})).await;
            let newer = async {
                polled.notified().await;
                call(&app, SHOWN, "inspect", json!({})).await
            };
            let (restarted, _) = tokio::join!(call(&app, SHOWN, "act", restart.clone()), newer);
            assert_eq!(words(&restarted), UNCONFIRMED);

            // Cancelled while the successor starts: the call ends there and leaves no inspection.
            let app = server(&base).await;
            call(&app, SHOWN, "inspect", json!({})).await;
            // Takes what the earlier search left notified.
            let _ = tokio::time::timeout(std::time::Duration::ZERO, polled.notified()).await;
            let cancel = CancellationToken::new();
            let params = json!({ "name": "act", "arguments": restart,
                "_meta": { "ai.opencode/sessionID": SHOWN } });
            let mut restarting = (crate::agent_tools::server(Vec::new()).call)(app.clone(), params, cancel.clone());
            tokio::select! {
                ended = &mut restarting => panic!("ended before looking for the successor: {ended}"),
                _ = polled.notified() => cancel.cancel(),
            }
            tokio::time::timeout(std::time::Duration::from_secs(20), restarting).await.expect("the search stops");
            assert!(app.automation_selections.get(SHOWN).is_none());
        })
        .await;
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn the_three_tools_are_listed_together_once_a_window_can_be_driven() {
    let base = std::env::temp_dir().join(format!("cn-automation-listed-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).unwrap();
    let app = server(&base).await;
    app.automation_pins.attach_window_for_test();
    let tools = crate::agent_tools::wanted(&app).await.0;
    let names: Vec<_> = tools.iter().filter_map(|tool| tool["name"].as_str()).collect();
    assert!(names.ends_with(&["inspect", "act", "screenshot"]), "{names:?}");
    drop(app);
    let _ = std::fs::remove_dir_all(&base);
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
    let [inspect, act, screenshot] = super::definitions();
    assert_eq!(inspect["name"], "inspect");
    assert_eq!(act["inputSchema"]["required"], json!(["action"]));
    assert_eq!(screenshot["inputSchema"]["additionalProperties"], false);
}
