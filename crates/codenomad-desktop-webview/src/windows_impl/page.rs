//! Windows WebView2 CDP executor for closed `PageOp` operations.
mod evaluate;

use super::{cdp, diagnostics};
use crate::{
    WebViewError,
    page::{PageArg, PageOp},
};
use serde_json::{Map, Value, json};
use std::sync::OnceLock;
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, CoTaskMemPWSTR,
    Microsoft::Web::WebView2::Win32::{ICoreWebView2, ICoreWebView2_11},
};
use windows_core::Interface;

const OBJECT_GROUP: &str = "codenomad-automation";

fn registry() -> &'static Value {
    static REGISTRY: OnceLock<Value> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        serde_json::from_str(include_str!("../../page/functions.generated.json"))
            .expect("generated fixed function registry")
    })
}

fn optional(key: &str, value: Option<&Value>) -> Value {
    let mut map = Map::new();
    if let Some(value) = value {
        map.insert(key.into(), value.clone());
    }
    Value::Object(map)
}

fn layout_viewport(metrics: &Value) -> &Value {
    metrics
        .get("cssLayoutViewport")
        .filter(|value| !value.is_null())
        .unwrap_or(&metrics["layoutViewport"])
}

/// `DOM.getNodeForLocation` takes document coordinates; hit-test carries viewport ones.
pub(crate) fn document_point(x: i64, y: i64, metrics: &Value) -> (i64, i64) {
    let viewport = layout_viewport(metrics);
    let page_x = viewport["pageX"].as_f64().unwrap_or(0.0).floor() as i64;
    let page_y = viewport["pageY"].as_f64().unwrap_or(0.0).floor() as i64;
    (x.saturating_add(page_x), y.saturating_add(page_y))
}

fn cdp_call(op: &PageOp) -> Result<(&'static str, Value), WebViewError> {
    match op {
        PageOp::Tree => Ok(("Accessibility.getFullAXTree", json!({}))),
        PageOp::Viewport => Ok(("Page.getLayoutMetrics", json!({}))),
        PageOp::ReleaseHandles => Ok((
            "Runtime.releaseObjectGroup",
            json!({ "objectGroup": OBJECT_GROUP }),
        )),
        PageOp::History { .. } => Ok(("Page.getNavigationHistory", json!({}))),
        PageOp::Resolve { node } => Ok((
            "DOM.resolveNode",
            json!({ "backendNodeId": node, "objectGroup": OBJECT_GROUP }),
        )),
        PageOp::ScrollIntoView { node } => Ok((
            "DOM.scrollIntoViewIfNeeded",
            json!({ "backendNodeId": node }),
        )),
        PageOp::Geometry { node } => Ok(("DOM.getContentQuads", json!({ "backendNodeId": node }))),
        PageOp::DescribeFileInput { node } => Ok((
            "DOM.describeNode",
            json!({ "backendNodeId": node, "depth": 0 }),
        )),
        PageOp::SetFileInputFiles { node, files } => Ok((
            "DOM.setFileInputFiles",
            json!({ "backendNodeId": node, "files": files }),
        )),
        PageOp::Evaluate {
            script,
            handle,
            deadline,
        } => evaluate::call(script, handle.as_deref(), *deadline),
        PageOp::Call {
            function,
            handle,
            args,
        } => {
            let def = registry()
                .get(*function)
                .ok_or(WebViewError::UnsupportedPlatform)?;
            let source = def["source"]
                .as_str()
                .ok_or(WebViewError::UnsupportedPlatform)?;
            let handle_result = def["handle"].as_bool().unwrap_or(false);
            if def["scope"] == "element" {
                let object_id = handle.as_deref().ok_or(WebViewError::InvalidBounds)?;
                let cdp_args: Vec<Value> = args
                    .iter()
                    .map(|arg| match arg {
                        PageArg::String(s) => json!({ "value": s }),
                        PageArg::Bool(b) => json!({ "value": b }),
                        PageArg::Strings(items) => json!({ "value": items }),
                        PageArg::Handle(h) => json!({ "objectId": h }),
                    })
                    .collect();
                Ok((
                    "Runtime.callFunctionOn",
                    json!({
                        "objectId": object_id,
                        "functionDeclaration": source,
                        "arguments": cdp_args,
                        "returnByValue": !handle_result,
                        "objectGroup": OBJECT_GROUP,
                    }),
                ))
            } else {
                let mut params = json!({ "expression": source });
                if handle_result {
                    params["objectGroup"] = json!(OBJECT_GROUP);
                } else {
                    params["returnByValue"] = json!(true);
                }
                Ok(("Runtime.evaluate", params))
            }
        }
        PageOp::Pointer(ev) => {
            let mut params = json!({
                "type": ev.kind,
                "x": ev.x,
                "y": ev.y,
                "modifiers": ev.modifiers,
            });
            if let Some(button) = ev.button {
                params["button"] = json!(button);
            }
            if let Some(buttons) = ev.buttons {
                params["buttons"] = json!(buttons);
            }
            if let Some(click_count) = ev.click_count {
                params["clickCount"] = json!(click_count);
            }
            Ok(("Input.dispatchMouseEvent", params))
        }
        PageOp::Wheel(ev) => Ok((
            "Input.dispatchMouseEvent",
            json!({
                "type": "mouseWheel",
                "x": ev.x,
                "y": ev.y,
                "deltaX": ev.delta_x,
                "deltaY": ev.delta_y,
                "modifiers": ev.modifiers,
            }),
        )),
        PageOp::Keyboard(ev) => {
            let mut params = json!({
                "type": ev.kind,
                "key": ev.key,
                "code": ev.code,
                "windowsVirtualKeyCode": ev.windows_virtual_key_code,
                "modifiers": ev.modifiers,
            });
            if let Some(text) = &ev.text {
                params["text"] = json!(text);
                params["unmodifiedText"] = json!(text);
            }
            if let Some(location) = ev.location {
                params["location"] = json!(location);
            }
            Ok(("Input.dispatchKeyEvent", params))
        }
        PageOp::InsertText { text } => Ok(("Input.insertText", json!({ "text": text }))),
        PageOp::Screenshot => Ok((
            "Page.captureScreenshot",
            json!({ "format": "png", "fromSurface": true }),
        )),
        PageOp::ResponseBody { request, .. } => {
            Ok(("Network.getResponseBody", json!({ "requestId": request })))
        }
        PageOp::Checkpoint
        | PageOp::HitTest { .. }
        | PageOp::SetFileChooserIntercept { .. }
        | PageOp::TakeFileChooser => Err(WebViewError::UnsupportedPlatform),
    }
}

fn normalize_result(op: &PageOp, raw: Value) -> Value {
    match op {
        PageOp::Resolve { .. } => optional("handle", raw.pointer("/object/objectId")),
        PageOp::Call { function, .. } => {
            if let Some(failure) = raw.get("exceptionDetails") {
                let message = failure
                    .pointer("/exception/description")
                    .or_else(|| failure.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                return json!({ "exception": message });
            }
            let handle_result = registry()
                .get(*function)
                .and_then(|def| def["handle"].as_bool())
                .unwrap_or(false);
            if handle_result {
                optional("handle", raw.pointer("/result/objectId"))
            } else {
                optional("value", raw.pointer("/result/value"))
            }
        }
        PageOp::Viewport => {
            let viewport = layout_viewport(&raw);
            let mut result = Map::new();
            if let Some(width) = viewport.get("clientWidth") {
                result.insert("width".into(), width.clone());
            }
            if let Some(height) = viewport.get("clientHeight") {
                result.insert("height".into(), height.clone());
            }
            Value::Object(result)
        }
        PageOp::HitTest { .. } => optional("node", raw.get("backendNodeId")),
        PageOp::DescribeFileInput { .. } => {
            let node = &raw["node"];
            let attrs = node["attributes"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let (pairs, _) = attrs.as_chunks::<2>();
            let attr = |name| {
                pairs
                    .iter()
                    .find(|pair| pair[0] == name)
                    .and_then(|pair| pair[1].as_str())
            };
            json!({
                "fileInput": node["localName"] == "input" && attr("type").is_some_and(|t| t.eq_ignore_ascii_case("file")),
                "multiple": attr("multiple").is_some(),
                "directory": attr("webkitdirectory").is_some(),
                "disabled": attr("disabled").is_some(),
            })
        }
        PageOp::History { .. } => {
            let entries = raw["entries"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let index = raw["currentIndex"]
                .as_u64()
                .and_then(|i| usize::try_from(i).ok())
                .filter(|&i| i < entries.len());
            let entry = |offset| entries.get(index?.checked_add_signed(offset)?);
            let id = |offset| entry(offset)?["id"].as_i64();
            let title = entry(0)
                .and_then(|entry| entry["title"].as_str())
                .unwrap_or("");
            json!({
                "back": id(-1),
                "current": id(0),
                "forward": id(1),
                "url": entry(0).and_then(|item| item["url"].as_str()),
                "title": title.chars().take(2_048).collect::<String>(),
                "canGoBack": entry(-1).is_some(),
                "canGoForward": entry(1).is_some(),
            })
        }
        _ => raw,
    }
}

fn send_for_session(
    view: &ICoreWebView2,
    session: &str,
    method: &str,
    params: Value,
    done: impl FnOnce(Option<Value>) + 'static,
) -> bool {
    let Ok(view11) = view.cast::<ICoreWebView2_11>() else {
        return false;
    };
    let session_w = CoTaskMemPWSTR::from(session);
    let method_w = CoTaskMemPWSTR::from(method);
    let params_w = CoTaskMemPWSTR::from(params.to_string().as_str());
    let handler =
        CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |status, result| {
            done(status.ok().and_then(|_| serde_json::from_str(&result).ok()));
            Ok(())
        }));
    // SAFETY: STA COM interface; WebView2 retains `handler` until completion.
    unsafe {
        view11.CallDevToolsProtocolMethodForSession(
            *session_w.as_ref().as_pcwstr(),
            *method_w.as_ref().as_pcwstr(),
            *params_w.as_ref().as_pcwstr(),
            &handler,
        )
    }
    .is_ok()
}

struct CallbackGuard(Option<crate::SnapshotCallback>);

impl CallbackGuard {
    fn new(callback: crate::SnapshotCallback) -> Self {
        Self(Some(callback))
    }

    fn finish(mut self, result: Result<String, WebViewError>) {
        if let Some(callback) = self.0.take() {
            callback(result);
        }
    }
}

impl Drop for CallbackGuard {
    fn drop(&mut self) {
        if let Some(callback) = self.0.take() {
            callback(Err(WebViewError::RuntimeInitFailed));
        }
    }
}

pub(super) fn execute(
    view: ICoreWebView2,
    op: PageOp,
    diagnostics: &diagnostics::Buffer,
    callback: crate::SnapshotCallback,
) -> Result<(), WebViewError> {
    op.validate()?;
    match op {
        PageOp::Checkpoint => {
            callback(Ok("{}".into()));
            return Ok(());
        }
        PageOp::HitTest { x, y } => {
            let view_next = view.clone();
            let guard = CallbackGuard::new(callback);
            if !cdp::send(&view, "Page.getLayoutMetrics", json!({}), move |metrics| {
                let Some(metrics) = metrics else {
                    guard.finish(Err(WebViewError::RuntimeInitFailed));
                    return;
                };
                let (doc_x, doc_y) = document_point(x, y, &metrics);
                let _ = cdp::send(
                    &view_next,
                    "DOM.getNodeForLocation",
                    json!({
                        "x": doc_x,
                        "y": doc_y,
                        "includeUserAgentShadowDOM": false,
                        "ignorePointerEventsNone": false,
                    }),
                    move |result| {
                        let out = result
                            .map(|raw| normalize_result(&PageOp::HitTest { x, y }, raw).to_string())
                            .ok_or(WebViewError::RuntimeInitFailed);
                        guard.finish(out);
                    },
                );
            }) {
                return Err(WebViewError::RuntimeInitFailed);
            }
            return Ok(());
        }
        PageOp::SetFileChooserIntercept { enabled } => {
            const INTERCEPT: &str = "Page.setInterceptFileChooserDialog";
            // Blink intercepts only for a session whose `Page` domain is enabled. A session
            // runs its commands in the order sent.
            let [first, last] = if enabled {
                diagnostics.take_file_chooser();
                [
                    ("Page.enable", json!({})),
                    (INTERCEPT, json!({ "enabled": true })),
                ]
            } else {
                [
                    (INTERCEPT, json!({ "enabled": false })),
                    ("Page.disable", json!({})),
                ]
            };
            let guard = CallbackGuard::new(callback);
            let sent = cdp::send(&view, first.0, first.1, |_| {})
                && cdp::send(&view, last.0, last.1, move |result| {
                    guard.finish(
                        result
                            .map(|_| "{}".into())
                            .ok_or(WebViewError::RuntimeInitFailed),
                    );
                });
            return sent.then_some(()).ok_or(WebViewError::RuntimeInitFailed);
        }
        PageOp::TakeFileChooser => {
            let diagnostics = diagnostics.clone();
            let guard = CallbackGuard::new(callback);
            // Barrier: a chooser opened by earlier input is announced before this reply.
            let params = json!({ "expression": "0" });
            let sent = cdp::send(&view, "Runtime.evaluate", params, move |result| {
                guard.finish(
                    result
                        .map(|_| diagnostics.take_file_chooser().to_string())
                        .ok_or(WebViewError::RuntimeInitFailed),
                );
            });
            return sent.then_some(()).ok_or(WebViewError::RuntimeInitFailed);
        }
        PageOp::ResponseBody {
            ref request,
            session: Some(ref session),
        } => {
            let params = json!({ "requestId": request });
            let guard = CallbackGuard::new(callback);
            if !send_for_session(
                &view,
                session,
                "Network.getResponseBody",
                params,
                move |result| {
                    guard.finish(
                        result
                            .map(|raw| raw.to_string())
                            .ok_or(WebViewError::RuntimeInitFailed),
                    );
                },
            ) {
                return Err(WebViewError::RuntimeInitFailed);
            }
            return Ok(());
        }
        _ => {}
    }

    let (method, params) = cdp_call(&op)?;
    let guard = CallbackGuard::new(callback);
    if matches!(op, PageOp::Evaluate { .. }) {
        return cdp::send_raw(&view, method, params, move |result| {
            guard.finish(
                result
                    .map(|raw| evaluate::normalize(&raw).to_string())
                    .ok_or(WebViewError::RuntimeInitFailed),
            );
        })
        .then_some(())
        .ok_or(WebViewError::RuntimeInitFailed);
    }
    if !cdp::send(&view, method, params, move |result| {
        let out = result
            .map(|raw| normalize_result(&op, raw).to_string())
            .ok_or(WebViewError::RuntimeInitFailed);
        guard.finish(out);
    }) {
        return Err(WebViewError::RuntimeInitFailed);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_exposes_only_the_adjacent_ids_even_with_matching_urls_and_titles() {
        let entries =
            [4, 6, 7, 8].map(|id| json!({"id":id, "url":"https://same.test/", "title":"Same"}));
        let history = normalize_result(
            &PageOp::History { capture: true },
            json!({"currentIndex":2, "entries":entries}),
        );
        assert_eq!(
            history,
            json!({
                "back":6, "current":7, "forward":8,
                "url":"https://same.test/",
                "title":"Same", "canGoBack":true, "canGoForward":true,
            })
        );
    }

    #[test]
    fn history_keeps_the_reverse_id_after_popstate_rewrites_the_destination() {
        let other = normalize_result(
            &PageOp::History { capture: false },
            json!({
                "currentIndex": 0, "entries": [
                    {"url":"https://same.test/#section", "id":6},
                    {"url":"https://same.test/", "id":7}
                ],
            }),
        );
        assert_eq!(other["current"], 6);
        assert_eq!(other["forward"], 7);
        assert_eq!(other["url"], "https://same.test/#section");
    }

    #[test]
    fn file_input_operations_use_the_exact_backend_node_and_paths() {
        let (method, params) = cdp_call(&PageOp::DescribeFileInput { node: 42 }).unwrap();
        assert_eq!(method, "DOM.describeNode");
        assert_eq!(params["backendNodeId"], 42);
        let input = normalize_result(
            &PageOp::DescribeFileInput { node: 42 },
            json!({
                "node": {"localName":"input","attributes":["type","FILE","multiple",""]}
            }),
        );
        assert_eq!(input["fileInput"], true);
        assert_eq!(input["multiple"], true);
        let paths = vec![r"C:\temp\CV résumé.pdf".to_owned()];
        let (method, params) = cdp_call(&PageOp::SetFileInputFiles {
            node: 42,
            files: paths.clone(),
        })
        .unwrap();
        assert_eq!(method, "DOM.setFileInputFiles");
        assert_eq!(params, json!({"backendNodeId":42,"files":paths}));
    }

    #[test]
    fn hit_test_adds_layout_viewport_scroll_offset() {
        let metrics = json!({ "cssLayoutViewport": { "pageX": 5.2, "pageY": 2900.9 } });
        assert_eq!(document_point(25, 20, &metrics), (30, 2920));
        let legacy = json!({ "layoutViewport": { "pageX": 12.0, "pageY": 40.0 } });
        assert_eq!(document_point(3, 4, &legacy), (15, 44));
    }

    #[test]
    fn cdp_call_passes_arguments_by_value_never_interpolated_into_source() {
        let op = PageOp::Call {
            function: "set-value",
            handle: Some("obj-1".into()),
            args: vec![PageArg::String("\";evil()".into()), PageArg::Bool(false)],
        };
        let (method, params) = cdp_call(&op).unwrap();
        assert_eq!(method, "Runtime.callFunctionOn");
        assert_eq!(params["arguments"][0]["value"], "\";evil()");
        assert!(
            !params["functionDeclaration"]
                .as_str()
                .unwrap()
                .contains("evil()")
        );
    }

    #[test]
    fn evaluate_uses_fixed_methods_without_a_user_gesture() {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        for (handle, expected_method, source_field, script) in [
            (
                None,
                "Runtime.evaluate",
                "expression",
                "document.title; // title",
            ),
            (
                Some("element-1"),
                "Runtime.callFunctionOn",
                "functionDeclaration",
                "element => element.title",
            ),
        ] {
            let (method, params) = cdp_call(&PageOp::Evaluate {
                script: script.into(),
                handle: handle.map(str::to_owned),
                deadline,
            })
            .unwrap();
            assert_eq!(method, expected_method);
            assert_eq!(params["awaitPromise"], true);
            assert_eq!(params["returnByValue"], true);
            assert_eq!(params["userGesture"], false);
            assert_eq!(params["objectGroup"], OBJECT_GROUP);
            let source = params[source_field].as_str().unwrap();
            let delay = source
                .split_once("setTimeout(() => resolve(\"t\"), ")
                .unwrap()
                .1
                .split_once(')')
                .unwrap()
                .0
                .parse::<u64>()
                .unwrap();
            assert!((1..=2000).contains(&delay));
            assert!(!source.contains("Date.now"));
            assert!(source.contains(r#"typeof item === "string" ? item.toWellFormed() : item"#));
            if let Some(handle) = handle {
                assert_eq!(params["objectId"], handle);
                assert_eq!(
                    params["arguments"],
                    json!([{ "objectId": handle }, { "value": script }])
                );
                assert!(!source.contains(script));
                assert!(params.get("timeout").is_none()); // CDP only accepts timeout for Runtime.evaluate.
            } else {
                assert!(source.contains(script));
                assert_eq!(params["timeout"], delay);
                assert!(params.get("contextId").is_none()); // The main frame's default context.
            }
        }
    }

    #[test]
    fn evaluate_normalizes_json_exceptions_and_unserializable_or_large_results() {
        let normalize =
            |value: &str| evaluate::normalize(&json!({"result":{"value":value}}).to_string());
        assert_eq!(normalize("vnull"), json!({"value":null}));
        assert_eq!(normalize("v[1, false]"), json!({"value":[1,false]}));
        assert_eq!(
            normalize("v[\"clipped \u{fffd}\", \"intact 😀\"]"),
            json!({"value":["clipped \u{fffd}", "intact 😀"]})
        );
        let exception = |size| {
            evaluate::normalize(
                &json!({"exceptionDetails":{"exception":{"description":"é".repeat(size)}}})
                    .to_string(),
            )
        };
        let error = exception(850);
        assert!(error["error"].as_str().unwrap().ends_with(&"é".repeat(800)));
        assert!(!error["error"].as_str().unwrap().contains(&"é".repeat(801)));
        assert!(
            normalize("eError: failed")["error"]
                .as_str()
                .unwrap()
                .contains("Error: failed")
        );
        assert!(
            normalize("eUnknown exception")["error"]
                .as_str()
                .unwrap()
                .ends_with("Unknown exception")
        );
        assert!(
            normalize("vinvalid")["error"]
                .as_str()
                .unwrap()
                .contains("not JSON-serializable")
        );
        assert!(
            normalize(&format!("v{}", json!("é".repeat(55_000))))["error"]
                .as_str()
                .unwrap()
                .contains("100 KiB")
        );
        assert_eq!(
            normalize("s")["error"],
            "Unknown or stale ref in this preview"
        );
        assert!(
            normalize("t")["error"]
                .as_str()
                .unwrap()
                .contains("deadline")
        );
        assert!(
            exception(evaluate::MAX_CDP_BYTES)["error"]
                .as_str()
                .unwrap()
                .contains("100 KiB")
        );
        assert!(
            evaluate::normalize(&"!".repeat(evaluate::MAX_CDP_BYTES + 1))["error"]
                .as_str()
                .unwrap()
                .contains("100 KiB")
        );
    }

    #[test]
    fn callback_guard_settles_once_on_drop_or_finish() {
        use std::{cell::RefCell, rc::Rc};

        let calls: Rc<RefCell<Vec<Result<String, WebViewError>>>> =
            Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&calls);
        let guard = CallbackGuard::new(Box::new(move |res| seen.borrow_mut().push(res)));
        drop(guard);
        assert_eq!(
            calls.borrow().as_slice(),
            &[Err(WebViewError::RuntimeInitFailed)]
        );

        let calls2: Rc<RefCell<Vec<Result<String, WebViewError>>>> =
            Rc::new(RefCell::new(Vec::new()));
        let seen2 = Rc::clone(&calls2);
        let guard2 = CallbackGuard::new(Box::new(move |res| seen2.borrow_mut().push(res)));
        guard2.finish(Ok("{}".into()));
        assert_eq!(calls2.borrow().as_slice(), &[Ok("{}".to_owned())]);
    }
}
