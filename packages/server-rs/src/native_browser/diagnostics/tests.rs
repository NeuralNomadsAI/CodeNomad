use serde_json::{Value, json};

use super::model::HopWire;
use super::{Diagnostics, MAX_RETAINED_MESSAGES, MAX_RETAINED_REQUESTS, ResponseBodyPlan};

fn page_ctx_read(events: Vec<Value>, next: u64) -> Value {
    json!({
        "epoch": "1:1",
        "events": events,
        "next": next,
        "lost": { "messages": 0, "requests": 0 },
        "lostRequests": [],
        "more": false,
        "contexts": [{ "id": 1, "page": true }, { "id": 2, "page": false }],
    })
}

#[test]
fn console_filters_non_page_worlds_levels_and_bounds_ring_buffer() {
    let mut diag = Diagnostics::default();
    let mut events = vec![
        json!({
            "method": "Runtime.consoleAPICalled",
            "params": { "executionContextId": 2, "type": "error", "args": [{ "value": "isolated world" }] }
        }),
        json!({
            "method": "Runtime.consoleAPICalled",
            "params": { "executionContextId": 1, "type": "debug", "args": [{ "value": "dbg" }] }
        }),
        json!({
            "method": "Runtime.consoleAPICalled",
            "params": { "executionContextId": 1, "type": "error", "args": [{ "value": "boom" }] }
        }),
    ];
    for i in 0..MAX_RETAINED_MESSAGES + 5 {
        events.push(json!({
            "method": "Log.entryAdded",
            "params": { "entry": { "level": "info", "text": format!("msg-{i}") } }
        }));
    }
    assert!(diag.ingest(&page_ctx_read(events, 600)));
    let errors = diag.console(Some("error"), Some(10));
    assert!(errors["messages"].as_array().unwrap().is_empty()); // evicted by 505 newer info msgs
    assert_eq!(errors["dropped"], 7);

    let latest = diag.console(Some("info"), Some(2));
    let msgs = latest["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0]["text"], format!("msg-{}", MAX_RETAINED_MESSAGES + 3));
    assert_eq!(msgs[1]["text"], format!("msg-{}", MAX_RETAINED_MESSAGES + 4));
    assert_eq!(latest["truncated"], true);
}

#[test]
fn network_redacts_sensitive_headers_merges_extra_info_and_bounds_retention() {
    let mut diag = Diagnostics::default();
    let read = page_ctx_read(
        vec![
            json!({
                "method": "Network.requestWillBeSentExtraInfo",
                "params": { "requestId": "r1", "headers": { "Cookie": "secret=1", "Authorization": "Bearer x", "X-Test": "ok" } }
            }),
            json!({
                "method": "Network.requestWillBeSent",
                "params": {
                    "requestId": "r1",
                    "timestamp": 1.0,
                    "wallTime": 100.0,
                    "type": "Fetch",
                    "request": { "url": "https://api.example.test/v1/items", "method": "POST", "headers": {}, "postData": "{\"a\":1}", "hasPostData": true }
                }
            }),
            json!({
                "method": "Network.responseReceived",
                "params": {
                    "requestId": "r1",
                    "response": { "status": 200, "mimeType": "application/json", "headers": { "Set-Cookie": "sid=abc", "Content-Type": "application/json" } }
                }
            }),
            json!({
                "method": "Network.loadingFinished",
                "params": { "requestId": "r1", "timestamp": 1.25 }
            }),
        ],
        4,
    );
    assert!(diag.ingest(&read));
    let listed = diag.list(Some("/v1/items"), Some("fetch"), Some(10));
    let reqs = listed["requests"].as_array().unwrap();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0]["statusCode"], 200);
    assert_eq!(reqs[0]["state"], "completed");
    let id = reqs[0]["id"].as_str().unwrap();

    let (base, plan, max_chars) = diag.prepare_get(id, true, true, Some(50)).unwrap();
    assert!(matches!(plan, ResponseBodyPlan::Fetch { .. }));
    let req_headers = base["requestHeaders"].as_array().unwrap();
    assert!(req_headers.iter().any(|h| h["name"] == "cookie" && h["value"] == "<redacted>"));
    assert!(req_headers.iter().any(|h| h["name"] == "authorization" && h["value"] == "<redacted>"));
    assert!(req_headers.iter().any(|h| h["name"] == "x-test" && h["value"] == "ok"));
    let res_headers = base["responseHeaders"].as_array().unwrap();
    assert!(res_headers.iter().any(|h| h["name"] == "set-cookie" && h["value"] == "<redacted>"));
    assert_eq!(base["requestBody"]["state"], "text");
    assert_eq!(base["requestBody"]["text"], "{\"a\":1}");

    let body = Diagnostics::format_fetched_body(Some(&json!({ "body": "aGVsbG8=", "base64Encoded": true })), max_chars);
    assert_eq!(body, json!({ "state": "text", "text": "hello", "truncated": false }));
}

#[test]
fn websocket_transitions_and_wire_header_precedence_match_machine() {
    let mut diag = Diagnostics::default();
    let read = page_ctx_read(
        vec![
            // Console trace maps to info.
            json!({
                "method": "Runtime.consoleAPICalled",
                "params": { "executionContextId": 1, "type": "trace", "args": [{ "value": "stack" }] }
            }),
            // Pre-handshake WebSocket closed -> failed.
            json!({
                "method": "Network.webSocketCreated",
                "params": { "requestId": "ws-fail", "url": "wss://example.test/fail" }
            }),
            json!({
                "method": "Network.webSocketWillSendHandshakeRequest",
                "params": { "requestId": "ws-fail", "timestamp": 1.0, "wallTime": 100.0, "request": { "headers": {} } }
            }),
            json!({
                "method": "Network.webSocketClosed",
                "params": { "requestId": "ws-fail", "timestamp": 1.2 }
            }),
            // Wire ExtraInfo arrives before ws.created; wire headers & status win over renderer.
            json!({
                "method": "Network.requestWillBeSentExtraInfo",
                "params": { "requestId": "ws-ok", "headers": { "X-Client": "wire-req", "Cookie": "secret" } }
            }),
            json!({
                "method": "Network.responseReceivedExtraInfo",
                "params": { "requestId": "ws-ok", "statusCode": 101, "headers": { "X-Server": "wire-res", "Set-Cookie": "sid=1" } }
            }),
            json!({
                "method": "Network.webSocketCreated",
                "params": { "requestId": "ws-ok", "url": "wss://example.test/ok" }
            }),
            json!({
                "method": "Network.webSocketWillSendHandshakeRequest",
                "params": {
                    "requestId": "ws-ok",
                    "timestamp": 2.0,
                    "wallTime": 250.0,
                    "request": { "headers": { "X-Client": "renderer-req", "Upgrade": "websocket" } }
                }
            }),
            json!({
                "method": "Network.webSocketHandshakeResponseReceived",
                "params": {
                    "requestId": "ws-ok",
                    "timestamp": 2.1,
                    "response": { "status": 200, "headers": { "X-Server": "renderer-res", "Connection": "Upgrade" } }
                }
            }),
            // Post-handshake close does not flip completed WebSocket to failed.
            json!({
                "method": "Network.webSocketClosed",
                "params": { "requestId": "ws-ok", "timestamp": 2.5 }
            }),
        ],
        10,
    );
    assert!(diag.ingest(&read));

    let console = diag.console(Some("info"), Some(10));
    let msgs = console["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0]["level"], "info");

    let listed = diag.list(None, Some("websocket"), Some(10));
    let reqs = listed["requests"].as_array().unwrap();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0]["state"], "failed");
    assert_eq!(reqs[0]["failure"], "Closed before the handshake completed");

    assert_eq!(reqs[1]["state"], "completed");
    assert_eq!(reqs[1]["statusCode"], 101);
    assert_eq!(reqs[1]["timestampMs"], 250_000.0);
    let ok_id = reqs[1]["id"].as_str().unwrap();
    let (detail, _, _) = diag.prepare_get(ok_id, false, false, None).unwrap();
    let req_headers = detail["requestHeaders"].as_array().unwrap();
    assert!(req_headers.iter().any(|h| h["name"] == "x-client" && h["value"] == "wire-req"));
    assert!(req_headers.iter().any(|h| h["name"] == "upgrade" && h["value"] == "websocket"));
    assert!(req_headers.iter().any(|h| h["name"] == "cookie" && h["value"] == "<redacted>"));
    let res_headers = detail["responseHeaders"].as_array().unwrap();
    assert!(res_headers.iter().any(|h| h["name"] == "x-server" && h["value"] == "wire-res"));
    assert!(res_headers.iter().any(|h| h["name"] == "connection" && h["value"] == "Upgrade"));
    assert!(res_headers.iter().any(|h| h["name"] == "set-cookie" && h["value"] == "<redacted>"));
}

#[test]
fn omitted_has_extra_info_closes_wire_and_stashed_chains_are_cleaned() {
    let mut diag = Diagnostics::default();
    let read = page_ctx_read(
        vec![
            // Cached/synthetic response with omitted hasExtraInfo must close wire so later ExtraInfo cannot bind to it.
            json!({
                "method": "Network.requestWillBeSent",
                "params": {
                    "requestId": "cached-1",
                    "timestamp": 1.0,
                    "wallTime": 100.0,
                    "type": "Fetch",
                    "request": { "url": "https://example.test/cached", "method": "GET", "headers": {} }
                }
            }),
            json!({
                "method": "Network.responseReceived",
                "params": {
                    "requestId": "cached-1",
                    "response": { "status": 200, "mimeType": "text/plain", "headers": { "X-Cached": "1" } }
                }
            }),
            json!({
                "method": "Network.responseReceivedExtraInfo",
                "params": { "requestId": "cached-1", "statusCode": 304, "headers": { "X-Late": "wrong" } }
            }),
            // Stashed hop-less chains cleaned on loadingFinished, loadingFailed, and Target.detachedFromTarget.
            json!({
                "method": "Network.requestWillBeSentExtraInfo",
                "params": { "requestId": "stash-fin", "headers": { "X-A": "1" } }
            }),
            json!({
                "method": "Network.loadingFinished",
                "params": { "requestId": "stash-fin", "timestamp": 1.1 }
            }),
            json!({
                "method": "Network.requestWillBeSentExtraInfo",
                "params": { "requestId": "stash-fail", "headers": { "X-B": "1" } }
            }),
            json!({
                "method": "Network.loadingFailed",
                "params": { "requestId": "stash-fail", "timestamp": 1.2, "errorText": "aborted" }
            }),
            json!({
                "method": "Network.requestWillBeSentExtraInfo",
                "session": "frame-1",
                "params": { "requestId": "stash-detach", "headers": { "X-C": "1" } }
            }),
            json!({
                "method": "Target.detachedFromTarget",
                "params": { "sessionId": "frame-1" }
            }),
        ],
        9,
    );
    assert!(diag.ingest(&read));
    assert!(!diag.chains.contains_key(":stash-fin"));
    assert!(!diag.chains.contains_key(":stash-fail"));
    assert!(!diag.chains.contains_key("frame-1:stash-detach"));
    assert!(diag.stashed.is_empty());

    let cached_chain = diag.chains.get(":cached-1").unwrap();
    assert_eq!(cached_chain.hops[0].status_code, Some(200));
    assert_eq!(cached_chain.hops[0].wire, HopWire::None);
    // The extra info was queued on response_wire rather than mutating the closed hop.
    assert_eq!(cached_chain.response_wire.len(), 1);

    // Evicting cached-1 past MAX_RETAINED_REQUESTS must remove the chain even though response_wire is non-empty.
    let mut flood = Vec::new();
    for i in 0..MAX_RETAINED_REQUESTS {
        flood.push(json!({
            "method": "Network.requestWillBeSent",
            "params": {
                "requestId": format!("fill-{i}"),
                "timestamp": 2.0 + i as f64 * 0.001,
                "wallTime": 200.0,
                "type": "Fetch",
                "request": { "url": format!("https://example.test/{i}"), "method": "GET", "headers": {} }
            }
        }));
    }
    assert!(diag.ingest(&page_ctx_read(flood, 9 + MAX_RETAINED_REQUESTS as u64)));
    assert!(!diag.chains.contains_key(":cached-1"));
    assert!(diag.chains.len() <= MAX_RETAINED_REQUESTS);
}
