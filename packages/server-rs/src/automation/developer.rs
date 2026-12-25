//! The exact-window bridge. The host drives the page; only the bridge issues inspection receipts.
pub(super) mod channel;
mod pins;
pub(super) mod restart;
pub(in crate::automation) mod tools;
mod windows;

use std::time::Duration;

use axum::{
    Json,
    http::StatusCode as Status,
    response::{IntoResponse, Response},
};
use futures_util::{StreamExt, future::join_all, stream};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{NATIVE, actions, diagnostics, refuse, result};
pub use pins::Pins;

const TARGETS: usize = 16;
const PROBE: Duration = Duration::from_secs(2);
const TARGET_GONE: &str = "The selected window is unavailable; choose a window in inspect({targets:true})";
const STALE_DOCUMENT: &str = "The selected window document changed; inspect again";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Target {
    native_identity: String,
    run_id: String,
    #[serde(flatten)]
    window: Window,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Window {
    window_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    window_instance: Option<String>,
}

#[derive(Clone, Debug)]
struct Pin {
    target: Target,
    document: Option<String>,
}

impl Target {
    fn parse(value: &Value) -> Option<Self> {
        let parts = value.as_str()?.split('/').collect::<Vec<_>>();
        if !(3..=4).contains(&parts.len())
            || parts.iter().any(|s| {
                !(1..=128).contains(&s.len()) || !s.bytes().all(|c| c.is_ascii_alphanumeric() || b"_.:-".contains(&c))
            })
        {
            return None;
        }
        Some(Self {
            native_identity: parts[0].into(),
            run_id: parts[1].into(),
            window: Window { window_id: parts[2].into(), window_instance: parts.get(3).map(|s| (*s).into()) },
        })
    }

    fn ready(native: &Value) -> Option<Self> {
        let status = &native["status"];
        if status["state"] != "ready" {
            return None;
        }
        serde_json::from_value(status.clone()).ok()
    }

    fn native_params(&self) -> Value {
        let mut params = json!(self.window);
        params["runId"] = json!(self.run_id);
        params
    }

    fn selector(&self) -> String {
        let mut selector = format!("{}/{}/{}", self.native_identity, self.run_id, self.window.window_id);
        if let Some(instance) = &self.window.window_instance {
            selector.push('/');
            selector.push_str(instance);
        }
        selector
    }

    async fn still_available(&self, pins: &Pins) -> bool {
        self.window.window_instance.is_none()
            || pins
                .windows
                .request("developer.status", self.native_params(), PROBE)
                .await
                .ok()
                .and_then(|native| Self::ready(&native))
                .as_ref()
                == Some(self)
    }

    async fn execute(
        &self,
        pins: &Pins,
        session: &str,
        document: Option<&str>,
        command: Value,
        deadline: Duration,
    ) -> Result<Value, Failure> {
        let mut params = self.native_params();
        params["sessionID"] = json!(session);
        params["command"] = command;
        if let Some(document) = document {
            params["document"] = json!(document);
        }
        let done = pins.windows.request("developer.execute", params, deadline).await.map_err(|error| {
            // The action itself can close the window, which then cannot answer.
            Failure::Action(if error == channel::DETACHED_ERROR {
                "The window closed or disconnected before answering. An action may have run: check the open windows first"
                    .into()
            } else {
                error
            })
        })?;
        match done["error"].as_str() {
            Some(error) if done["stage"] == "target" => Err(Failure::Target(error.into())),
            Some(error) if done["stage"] == "document" => Err(Failure::Document(error.into())),
            Some(error) => Err(Failure::Action(error.into())),
            None => Ok(done),
        }
    }

    async fn context(&self, pins: &Pins, session: &str) -> Result<Value, Failure> {
        let result = self.execute(pins, session, None, json!({ "action": "context" }), PROBE).await?;
        if !self.window.matches(&result["context"]) {
            return Err(Failure::Target("CodeNomad window or active session changed; inspect again".into()));
        }
        Ok(result)
    }
}

impl Window {
    fn matches(&self, context: &Value) -> bool {
        context["windowId"].as_str() == Some(&self.window_id)
            && match context.get("windowInstance") {
                None => self.window_instance.is_none(),
                Some(value) => value.as_str().is_some_and(|instance| Some(instance) == self.window_instance.as_deref()),
            }
    }
}

#[track_caller]
fn coded(status: Status, code: &str, error: &str) -> Response {
    if status.is_server_error() {
        diagnostics::error(status.as_u16(), error, std::panic::Location::caller());
    }
    (status, Json(json!({ "code": code, "error": error }))).into_response()
}

pub(super) fn stale_inspection() -> Response {
    coded(Status::CONFLICT, "stale-inspection", "A newer inspection selected the window")
}

fn unavailable(exact: bool, error: Option<&str>) -> Response {
    if exact {
        coded(Status::NOT_FOUND, "target-gone", TARGET_GONE)
    } else {
        coded(Status::NOT_FOUND, "no-window", error.unwrap_or("No ready CodeNomad window for this backend"))
    }
}

enum Failure {
    Target(String),
    Document(String),
    Action(String),
}

impl Failure {
    fn response(self, exact: bool) -> Response {
        match self {
            Self::Target(_) if exact => unavailable(true, None),
            Self::Document(message) => coded(Status::CONFLICT, "stale-document", &message),
            Self::Action(message) | Self::Target(message) => refuse(Status::CONFLICT, &message),
        }
    }
}

pub(super) fn selects_window(command: &Value) -> bool {
    command["action"] == "inspect" && command.get("ref").is_none_or(|r| *r == "")
}

pub(super) async fn handle(pins: &Pins, session: &str, mode: &str, body: &Value, inspection: Option<u64>) -> Response {
    let probe = mode == "developer-probe";
    let inventory = probe && body["purpose"] == "targets";
    let command = if probe {
        Value::Null
    } else {
        match actions::developer(&body["command"]) {
            Ok(command) => command,
            Err(error) => return refuse(Status::BAD_REQUEST, &error),
        }
    };
    let fresh = selects_window(&command);
    let explicit = match body.get("target") {
        Some(_) if probe && body["purpose"] != "target" => {
            return refuse(Status::BAD_REQUEST, "List windows or select an exact window");
        }
        Some(target) => match Target::parse(target) {
            Some(target) => Some(target),
            None => return refuse(Status::BAD_REQUEST, "Use a window identifier returned by inspect({targets:true})"),
        },
        None => None,
    };
    if inventory {
        return list_windows(pins, session).await;
    }
    let pin = (!probe).then(|| pins.get(session, &body["pin"])).flatten();
    if !probe && pin.is_none() && explicit.is_none() {
        if body.get("pin").is_some() {
            return coded(
                Status::NOT_FOUND,
                "target-gone",
                "The inspection is unavailable; choose a window in inspect({targets:true})",
            );
        }
        if !fresh {
            return coded(Status::NOT_FOUND, "inspect-required", "Run codenomad.inspect before acting on this window");
        }
    }
    let exact = explicit.as_ref().or_else(|| pin.as_ref().map(|pin| &pin.target));
    let is_exact = exact.is_some();
    let params = exact.map_or_else(|| json!({}), Target::native_params);
    let native = match pins.windows.request("developer.status", params, PROBE).await {
        Ok(native) => native,
        Err(error) => return unavailable(is_exact, Some(&error)),
    };
    let Some(target) = Target::ready(&native).filter(|target| exact.is_none_or(|exact| target == exact)) else {
        return unavailable(is_exact, None);
    };
    let run = &target.run_id;
    if probe {
        if explicit.is_none() && (pins.access(run, false).is_none() || target.context(pins, session).await.is_err()) {
            return unavailable(false, None);
        }
        let mut selected = json!(target);
        selected["available"] = json!(true);
        return result(selected);
    }

    if !fresh && pin.as_ref().is_none_or(|pin| pin.target != target) {
        return coded(Status::NOT_FOUND, "inspect-required", "Run codenomad.inspect before acting on this window");
    }

    let Some(access) = pins.access(run, explicit.is_some() && fresh) else {
        return refuse(Status::CONFLICT, "Developer CDP run is closed; inspect again");
    };
    let document = (!fresh).then(|| pin.as_ref().and_then(|pin| pin.document.as_deref())).flatten();
    let action = command["action"].as_str().unwrap_or_default();
    let capture = action == "inspect" || action == "screenshot";
    let inspecting = action == "inspect";
    let mut done = match target.execute(pins, session, document, command, NATIVE).await {
        Ok(done) => done,
        Err(error) => return error.response(is_exact),
    };
    if capture && !target.still_available(pins).await {
        return unavailable(is_exact, None);
    }
    if inspecting {
        let captured = match inspection_document(&target, &mut done, document) {
            Ok(captured) => captured,
            Err(error) => return error.response(is_exact),
        };
        if let Some(ticket) = inspection {
            let Some(pin) = pins.publish(session, ticket, access, Pin { target, document: captured }) else {
                return stale_inspection();
            };
            done["pin"] = json!(pin);
        }
        diagnostics::extend(&mut done, &native["logs"]);
    }
    result(done)
}

fn inspection_document(target: &Target, done: &mut Value, document: Option<&str>) -> Result<Option<String>, Failure> {
    if !target.window.matches(&done["context"]) {
        return Err(Failure::Target(TARGET_GONE.into()));
    }
    if !done["snapshot"].is_string() || !done["diagnostics"].is_array() {
        return Err(Failure::Action("CodeNomad returned an invalid inspection".into()));
    }
    let snapshot = done.as_object_mut().unwrap(); // Validated above.
    let captured =
        snapshot.remove("document").and_then(|value| value.as_str().filter(|s| !s.is_empty()).map(str::to_owned));
    if document.is_some() && document != captured.as_deref() {
        return Err(Failure::Document(STALE_DOCUMENT.into()));
    }
    if target.window.window_instance.is_some() && captured.is_none() {
        return Err(Failure::Action("CodeNomad page has no valid document context".into()));
    }
    if let Some(context) = snapshot.get_mut("context").and_then(Value::as_object_mut) {
        context.remove("sessionOpen");
    }
    Ok(captured)
}

async fn list_windows(pins: &Pins, session: &str) -> Response {
    let answers = pins.windows.request_all("developer.targets", &json!({}), PROBE).await;
    let ready: Vec<_> = answers
        .iter()
        .filter_map(|native| {
            let native = native.as_ref().ok()?;
            Some((native, Target::ready(native)?))
        })
        .collect();
    let Some((_, first)) = ready.first() else {
        let error = answers.iter().find_map(|native| native.as_ref().err());
        return unavailable(false, error.map(String::as_str));
    };
    let windows =
        join_all(ready.iter().map(|(native, target)| inventory_windows(pins, native, target, session))).await.concat();
    result(json!({
        "available": true, "nativeIdentity": first.native_identity, "runId": first.run_id, "windows": windows,
    }))
}

async fn inventory_windows(pins: &Pins, native: &Value, target: &Target, session: &str) -> Vec<Value> {
    let computer = native["computer"].as_str();
    let windows: Vec<_> = native["windows"]
        .as_array()
        .into_iter()
        .flatten()
        .take(TARGETS)
        .filter_map(|row| {
            let window: Window = serde_json::from_value(row.clone()).ok()?;
            let title = row["title"].as_str().map(str::to_owned);
            Some((Target { window, ..target.clone() }, row["focused"] == true, row["state"] == "open", title))
        })
        .collect();
    stream::iter(windows)
        .map(|(target, focused, open, title)| async move {
            let context = match target.context(pins, session).await {
                Ok(done) => Some(done),
                Err(Failure::Target(_)) if open => return None,
                Err(_) => None,
            };
            let context = context.as_ref().map(|done| &done["context"]);
            let mut row = inventory_row(&target.window, focused, session, context, computer);
            if let Some(title) = title {
                row["title"] = json!(title);
            }
            if open {
                row["state"] = json!("open");
                row["target"] = json!(target.selector());
            }
            Some(row)
        })
        .buffered(TARGETS)
        .filter_map(std::future::ready)
        .collect()
        .await
}

fn inventory_row(
    window: &Window,
    focused: bool,
    session: &str,
    context: Option<&Value>,
    computer: Option<&str>,
) -> Value {
    let mut row = json!(window);
    if let Some(computer) = computer {
        row["remote"] = json!(true);
        row["computer"] = json!(computer);
    }
    // `~` marks another server's conversation; for a remote window, that server is this one.
    let ours = |c: &Value| computer.is_some() || c["instanceId"].as_str().is_none_or(|id| !id.contains('~'));
    row["focused"] = json!(focused);
    row["session"] = json!(match context {
        Some(c) if c["sessionId"] == session && ours(c) => {
            // The workspace of the tab on screen, without a saved server's `~` prefix.
            if let Some(workspace) = c["instanceId"].as_str().and_then(|id| id.rsplit('~').next()) {
                row["workspaceId"] = json!(workspace);
            }
            if let Some(tab) = c["tabId"].as_str().filter(|tab| !tab.is_empty()) {
                row["tabId"] = json!(tab);
            }
            "visible"
        }
        Some(c) if c["sessionOpen"] == true => "open",
        Some(_) => "elsewhere",
        None => "unknown",
    });
    row
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn exact_target_includes_native_run_and_window_incarnation() {
        let target = Target::parse(&json!("tauri:test/run-1/window_1/incarnation.1")).unwrap();
        let mut status = json!({
            "state": "ready", "nativeIdentity": "tauri:test", "runId": "run-1",
            "windowId": "window_1", "windowInstance": "incarnation.1",
        });
        assert_eq!(
            target.native_params(),
            json!({"runId": "run-1", "windowId": "window_1", "windowInstance": "incarnation.1"})
        );
        assert_eq!(Target::ready(&json!({"status": status})).as_ref(), Some(&target));
        assert!(target.window.matches(&status));
        for (key, different) in [
            ("nativeIdentity", "tauri:other"),
            ("runId", "run-2"),
            ("windowId", "window_2"),
            ("windowInstance", "replacement"),
        ] {
            let saved = std::mem::replace(&mut status[key], json!(different));
            assert_ne!(Target::ready(&json!({"status": status})).as_ref(), Some(&target));
            status[key] = saved;
        }
        assert!(!target.window.matches(&json!({"windowId": "window_1"})));
        for input in ["tauri/run/window/", "/run/window", "tauri/run/w%2Fa", "tauri/run/w/ü", "tauri/run/w/i/extra"] {
            assert!(Target::parse(&json!(input)).is_none(), "{input}");
        }
    }

    #[test]
    fn inventory_distinguishes_presence_of_the_invoking_session() {
        let window = Target::parse(&json!("tauri:test/r/w/i")).unwrap().window;
        let row = |context: Option<Value>| inventory_row(&window, true, "caller", context.as_ref(), None);
        assert_eq!(
            row(Some(json!({"instanceId": "local", "sessionId": "caller", "tabId": "tab"}))),
            json!({"windowId":"w", "windowInstance":"i", "focused":true, "session":"visible", "tabId":"tab",
                "workspaceId":"local"})
        );
        assert_eq!(row(Some(json!({"instanceId": "host~remote", "sessionId": "caller"})))["session"], "elsewhere");
        assert_eq!(row(Some(json!({"sessionId": "other", "sessionOpen": true})))["session"], "open");
        assert_eq!(row(None)["session"], "unknown");
    }

    #[tokio::test]
    async fn secondary_window_routes_actions_and_capture_only_with_its_own_receipt() {
        use crate::host::native_parent::tests::REQUEST;
        const SETTINGS: &str = "rune:fixture/run/settings/s1";
        const MAIN: &str = "rune:fixture/run/main/m1";
        let open = std::sync::Arc::new(AtomicBool::new(true));
        let fake_open = open.clone();
        let host = move |method: &str, params: &Value| {
            let main = json!({"windowId":"main", "windowInstance":"m1", "focused":true,
                              "title":"CodeNomad Rune", "state":"open"});
            let settings = json!({"windowId":"settings", "windowInstance":"s1", "focused":false,
                                  "title":"Paramètres", "state":"open"});
            let is_open = fake_open.load(Ordering::Acquire);
            let selected = match params.get("windowId") {
                None => Some(&main),
                Some(id) if id == "main" && params["windowInstance"] == "m1" => Some(&main),
                Some(id) if id == "settings" && params["windowInstance"] == "s1" && is_open => Some(&settings),
                _ => None,
            };
            let mut status = json!({"nativeIdentity":"rune:fixture", "runId":"run", "state":"starting"});
            if let Some(selected) = selected {
                status["state"] = json!("ready");
                status["windowId"] = selected["windowId"].clone();
                status["windowInstance"] = selected["windowInstance"].clone();
            }
            Ok(match method {
                "developer.targets" => {
                    json!({"status":status, "windows":if is_open { vec![main,settings] } else { vec![main] }})
                }
                "developer.status" => json!({"status":status}),
                "developer.execute" => {
                    let selected = selected.expect("must not dispatch any action to a closed target");
                    assert_eq!(params["runId"], "run");
                    assert_eq!(params["sessionID"], "caller");
                    let context = json!({"windowId":selected["windowId"],"windowInstance":selected["windowInstance"]});
                    let section = selected["windowId"].as_str().unwrap();
                    match params["command"]["action"].as_str().unwrap() {
                        "context" => json!({"context":context}),
                        "inspect" => json!({"context":context,"snapshot":section,"diagnostics":[],"document":section}),
                        "click" | "screenshot" => {
                            assert_eq!(params["document"], "settings");
                            assert_eq!(section, "settings");
                            if params["command"]["action"] == "click" {
                                assert_eq!(params["command"]["ref"], "e1");
                                json!({})
                            } else {
                                json!({"image":{"data":"cG5n","mime":"image/png"}})
                            }
                        }
                        action => panic!("unexpected action {action}"),
                    }
                }
                method => panic!("unexpected request {method}"),
            })
        };
        REQUEST
            .scope(Box::new(host), async {
                let pins = Pins::default();
                let call = async |mode, body: Value| {
                    let ticket = selects_window(&body["command"]).then(|| pins.begin("caller", None).unwrap());
                    let response = if mode == "developer-restart" {
                        restart::dispatch(&pins, "caller", &body).await
                    } else {
                        handle(&pins, "caller", mode, &body, ticket).await
                    };
                    let status = response.status();
                    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
                    (status, serde_json::from_slice::<Value>(&body).unwrap())
                };
                let (_, inventory) = call("developer-probe", json!({"purpose":"targets"})).await;
                let rows = inventory["result"]["windows"].as_array().unwrap();
                assert_eq!(rows.len(), 2);
                assert_eq!(
                    rows[1],
                    json!({
                        "target":SETTINGS, "windowId":"settings","windowInstance":"s1","focused":false,
                        "session":"elsewhere","title":"Paramètres","state":"open",
                    })
                );

                let (status, main) = call("developer-execute", json!({"command":{"action":"inspect"}})).await;
                assert_eq!(status, Status::OK);
                assert_eq!(main["result"]["context"]["windowId"], "main");
                let (status, settings) =
                    call("developer-execute", json!({"target":SETTINGS,"command":{"action":"inspect"}})).await;
                assert_eq!(status, Status::OK);
                assert_eq!(settings["result"]["context"]["windowId"], "settings");
                let pin = &settings["result"]["pin"];
                let click = json!({"action":"click","ref":"e1"});
                let screenshot = json!({"action":"screenshot"});
                let (status, _) = call(
                    "developer-restart",
                    json!({
                        "pin":pin,"command":{
                            "nativeIdentity":"rune:fixture","runId":"run","windowId":"settings","windowInstance":"s1",
                            "restartId":"7c3e5066-017d-4ce1-a371-187ac459c4b2",
                        }
                    }),
                )
                .await;
                assert_eq!(status, Status::CONFLICT);
                assert!(pins.is_current("caller", pin.as_str().unwrap()));
                let (_, wrong) = call("developer-execute", json!({"target":MAIN,"pin":pin,"command":click})).await;
                assert_eq!(wrong["code"], "inspect-required");
                assert_eq!(
                    call("developer-execute", json!({"target":SETTINGS,"pin":pin,"command":click})).await.0,
                    Status::OK
                );
                let (status, capture) =
                    call("developer-execute", json!({"target":SETTINGS,"pin":pin,"command":screenshot})).await;
                assert_eq!(status, Status::OK);
                assert_eq!(capture["result"]["image"]["mime"], "image/png");
                assert_eq!(call("developer-execute", json!({"pin":pin,"command":screenshot})).await.0, Status::OK);

                open.store(false, Ordering::Release);
                let (_, inventory) = call("developer-probe", json!({"purpose":"targets"})).await;
                assert_eq!(inventory["result"]["windows"].as_array().unwrap().len(), 1);
                for command in [json!({"action":"inspect"}), click, screenshot] {
                    let (status, failure) =
                        call("developer-execute", json!({"target":SETTINGS,"pin":pin,"command":command})).await;
                    assert_eq!(status, Status::NOT_FOUND);
                    assert_eq!(failure["code"], "target-gone");
                }
            })
            .await;
    }
}
