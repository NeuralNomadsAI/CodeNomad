use serde_json::json;

use super::{frame::json_string_content_len, *};

const WS: &str = "11111111-1111-1111-1111-111111111111";
fn native(ws: &str, event: Value) -> Value {
    json!({"type":"instance.event","instanceId":ws,"event":event})
}
fn delta(session: &str, ordinal: u32, text: &str) -> Value {
    native(
        WS,
        json!({"type":"session.text.delta","data":{"sessionID":session,"assistantMessageID":"msg_1","ordinal":ordinal,"delta":text}}),
    )
}
fn status(status: &str) -> Value {
    json!({"type":"instance.eventStatus","instanceId":WS,"status":status,"generation":3})
}
fn drain(hub: &Hub, sub: &Sub) -> Vec<Value> {
    let mut out = vec![];
    while let Next::Frame(text) = hub.pop(sub) {
        out.push(serde_json::from_str(&text).unwrap());
    }
    out
}
fn text(events: &[Value], session: &str) -> String {
    events
        .iter()
        .filter(|e| e["event"]["data"]["sessionID"] == session)
        .filter_map(|e| e["event"]["data"]["delta"].as_str())
        .collect()
}

fn pending_changes(owner: &str, values: &[Value]) -> Vec<Value> {
    let hub = Hub::default();
    let sub = hub.subscribe();
    for value in values {
        hub.publish(json!({"type":"storage.stateChanged","owner":owner,"value":value}));
    }
    drain(&hub, &sub).into_iter().map(|mut frame| frame["value"].take()).collect()
}

#[test]
fn regression_events_notes_reach_both_packages() {
    let notes = [json!({"id":"panel.a"}), json!({"id":"panel.b"}), json!({"id":"panel.a"})];
    assert_eq!(pending_changes("panelScriptNotes", &notes), notes[..2]);
}

#[test]
fn regression_events_plugin_changes_reach_both_plugins() {
    let changes = [json!({"pluginId":"a","scope":"global"}), json!({"pluginId":"b","scope":"global"})];
    assert_eq!(pending_changes("panelPluginData", &changes), changes);
}

#[test]
fn regression_events_plugin_changes_reach_both_scopes() {
    let changes = [json!({"pluginId":"a","scope":"global"}), json!({"pluginId":"a","scope":"session"})];
    assert_eq!(pending_changes("panelPluginData", &changes), changes);
}

#[test]
fn regression_events_whole_owner_snapshots_still_supersede() {
    let snapshots = [json!({"n":1}), json!({"n":2})];
    assert_eq!(pending_changes("ui", &snapshots), snapshots[1..]);
}

#[test]
fn regression_events_first_fold_respects_retained_item_limit() {
    let hub = Hub::default();
    let sub = hub.subscribe();
    let first = "a".repeat(40 << 10);
    let last = "b".repeat(1 << 10);
    hub.publish(delta("ses_a", 0, &first));
    hub.publish(delta("ses_a", 0, &last));
    let sizes: Vec<_> = sub.queue.lock().unwrap().items.iter().map(|item| item.bytes).collect();
    assert_eq!(text(&drain(&hub, &sub), "ses_a"), first + &last);
    assert_eq!(hub.retained.load(Relaxed), 0);
    assert!(sizes.iter().all(|&n| n <= FOLD_BYTES), "retained item sizes {sizes:?}, limit {FOLD_BYTES}");
}

#[test]
fn a_reading_subscriber_receives_every_frame_unchanged() {
    let hub = Hub::default();
    let sub = hub.subscribe();
    for i in 0..3 {
        hub.publish(delta("ses_a", 0, &i.to_string()));
        assert_eq!(drain(&hub, &sub), [delta("ses_a", 0, &i.to_string())]);
    }
}

#[test]
fn a_large_inbox_attachment_projects_only_for_reference_subscribers() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let hub = Hub::default();
    let legacy = hub.subscribe();
    let references = hub.subscribe_to(true);
    let data = STANDARD.encode(vec![17; 255 * 1024]);
    let event = native(
        WS,
        json!({"type":"session.inbox.enqueued","data":{
            "sessionID":"ses_a","inboxID":"msg_seen","item":{"type":"user","payload":{
                "files":[{"name":"example.bin","mime":"application/octet-stream","data":data}]
            }}
        }}),
    );
    hub.publish(event.clone());
    hub.publish(delta("ses_a", 1, "follow-up"));
    let raw = drain(&hub, &legacy);
    assert_eq!(&raw[0], &event);
    assert!(raw[0].to_string().len() > 256 * 1024);
    let projected = drain(&hub, &references);
    let file = &projected[0]["event"]["data"]["item"]["payload"]["files"][0];
    assert_eq!(file["source"]["type"], "deferred");
    assert!(file.get("data").is_none());
    assert!(projected[0].to_string().len() < 1024);
    assert_eq!(projected[1], delta("ses_a", 1, "follow-up"));
}

#[test]
fn a_slow_subscriber_folds_deltas_without_crossing_other_events_of_the_session() {
    let hub = Hub::default();
    let (slow, fast) = (hub.subscribe(), hub.subscribe());
    let ended = native(
        WS,
        json!({"type":"session.text.ended","data":{"sessionID":"ses_a","assistantMessageID":"msg_1","ordinal":0,"text":"abcd"}}),
    );
    let mut sent = vec![];
    for event in [
        delta("ses_a", 0, "a"),
        delta("ses_b", 0, "x"),
        delta("ses_a", 0, "b"),
        delta("ses_a", 1, "c"),
        ended,
        delta("ses_a", 0, "d"),
    ] {
        hub.publish(event.clone());
        sent.push(event);
        assert_eq!(drain(&hub, &fast), [sent.last().unwrap().clone()]);
    }
    let got = drain(&hub, &slow);
    assert_eq!(got.len(), 5, "only a then b fold: another ordinal and the end are barriers");
    assert_eq!(got[0]["event"]["data"]["delta"], "ab");
    assert_eq!(got[2]["event"]["data"]["ordinal"], 1);
    assert_eq!(got[3]["event"]["type"], "session.text.ended");
    assert_eq!(text(&got, "ses_a"), text(&sent, "ses_a"), "no delta lost or doubled");
    assert_eq!(text(&got, "ses_b"), "x");
}

#[test]
fn state_events_keep_only_the_latest_and_statuses_are_never_folded() {
    let hub = Hub::default();
    let sub = hub.subscribe();
    let usage = |n: u32| native(WS, json!({"type":"session.usage.updated","data":{"sessionID":"ses_a","cost":n}}));
    let stored = |n: u32| json!({"type":"storage.configChanged","owner":"ui","value":{"n":n}});
    for event in [usage(1), stored(1), usage(2), stored(2), status("error"), status("connected"), stored(3)] {
        hub.publish(event);
    }
    let got = drain(&hub, &sub);
    let types: Vec<_> = got.iter().map(|e| e["status"].as_str().unwrap_or(e["type"].as_str().unwrap())).collect();
    assert_eq!(types, ["instance.event", "storage.configChanged", "error", "connected", "storage.configChanged"]);
    assert_eq!(got[0]["event"]["data"]["cost"], 2);
    assert_eq!(got[1]["value"]["n"], 2, "a status is a barrier");
}

#[test]
fn file_changes_fold_into_a_union_then_whole_directories() {
    let hub = Hub::default();
    let sub = hub.subscribe();
    let files = |paths: Vec<String>| {
        json!({"type":"workspace.filesChanged","workspaceId":WS,
        "changes": paths.into_iter().map(|p| json!({"directory":"/w","path":p})).collect::<Vec<_>>()})
    };
    hub.publish(files(vec!["a".into(), "b".into()]));
    hub.publish(files(vec!["b".into(), "c".into()]));
    assert_eq!(drain(&hub, &sub)[0]["changes"].as_array().unwrap().len(), 3);
    hub.publish(files(vec!["a".into()]));
    hub.publish(files((0..=CHANGES).map(|i| i.to_string()).collect()));
    assert_eq!(drain(&hub, &sub), [files(vec![".".into()])]);
}

#[test]
fn overflow_trades_the_heaviest_workspace_for_a_targeted_resync() {
    let hub = Hub::default();
    let other = "22222222-2222-2222-2222-222222222222";
    hub.publish(status("connected"));
    let sub = hub.subscribe();
    let big = "x".repeat(64 << 10);
    let started = |ws: &str, i: u32| {
        native(ws, json!({"type":"session.text.started","data":{"sessionID":"ses_a","n":i,"pad":big}}))
    };
    hub.publish(native(other, json!({"type":"session.text.started","data":{"sessionID":"ses_b"}})));
    for i in 0..(SUBSCRIBER_BYTES / big.len() as usize + 8) as u32 {
        hub.publish(started(WS, i));
    }
    hub.publish(json!({"type":"memory.changed"}));
    let got = drain(&hub, &sub);
    let summary: Vec<_> =
        got.iter().map(|e| e["status"].as_str().or(e["instanceId"].as_str()).unwrap_or("-")).collect();
    let tail = summary.iter().position(|s| *s == "error").expect("a resync is owed");
    assert_eq!(&summary[..2], ["connected", other], "the replayed status and the other workspace stay");
    assert_eq!(summary[tail + 1], "connected", "error then the current status");
    assert_eq!(got[tail]["reason"], BACKLOG);
    assert_eq!(summary.iter().filter(|s| **s == "error").count(), 1, "one resync per workspace while owed");
    assert!(
        summary[tail + 2..].iter().all(|s| *s == WS || *s == "-"),
        "later frames of the workspace follow the resync"
    );
    assert!(got.iter().map(|e| e.to_string().len()).sum::<usize>() <= SUBSCRIBER_BYTES + (big.len() + 512) * 2);
    assert_eq!(hub.retained.load(Relaxed), 0, "sent frames release the shared budget");
}

#[test]
fn untargetable_overflow_resyncs_every_workspace_and_closes() {
    let hub = Hub::default();
    hub.publish(status("connected"));
    let sub = hub.subscribe();
    drain(&hub, &sub);
    let big = "y".repeat(256 << 10);
    for i in 0..(SUBSCRIBER_BYTES / big.len() + 4) {
        hub.publish(json!({"type":"workspace.created","workspace":{"id":i,"pad":big}}));
    }
    hub.publish(json!({"type":"memory.changed"}));
    let got = drain(&hub, &sub);
    assert_eq!(
        got,
        [
            json!({"type":"instance.eventStatus","instanceId":WS,"status":"error","generation":3,"reason":BACKLOG}),
            status("connected")
        ]
    );
    assert!(matches!(hub.pop(&sub), Next::Closed));
    hub.unsubscribe(&sub);
    assert_eq!(hub.retained.load(Relaxed), 0);
}

#[test]
fn statuses_replay_to_new_subscribers_until_the_workspace_stops() {
    let hub = Hub::default();
    hub.publish(status("connecting"));
    hub.publish(status("connected"));
    assert_eq!(drain(&hub, &hub.subscribe()), [status("connected")]);
    hub.publish(json!({"type":"instance.eventStatus","instanceId":WS,"status":"disconnected","generation":3,"reason":"workspace stopped"}));
    assert!(drain(&hub, &hub.subscribe()).is_empty());
}

#[test]
fn the_latest_quota_waits_replay_to_new_subscribers() {
    let hub = Hub::default();
    let waits = |value: Value| json!({"type":"storage.stateChanged","owner":"quotaWaits","value":value});
    hub.publish(waits(json!({"ses_a":{"at":1,"integration":"openai"}})));
    hub.publish(waits(json!({})));
    assert_eq!(drain(&hub, &hub.subscribe()), [waits(json!({}))]);
}

#[test]
fn shared_budget_recovers_the_slowest_queues_without_dropping_the_fast_stream() {
    let hub = Hub::default();
    hub.publish(status("connected"));
    let mut slow = Vec::new();
    for _ in 0..16 {
        slow.push(hub.subscribe());
    }
    let fast = hub.subscribe();
    assert_eq!(drain(&hub, &fast), [status("connected")]);
    let pad = "x".repeat(256 << 10);
    for i in 0..16 {
        let frame = native(WS, json!({"type":"session.text.started","data":{"sessionID":"ses_a","n":i,"pad":pad}}));
        hub.publish(frame.clone());
        assert!(hub.retained.load(Relaxed) <= RETAINED_BYTES);
        assert_eq!(drain(&hub, &fast), [frame]);
    }
    assert!(slow.iter().any(|s| drain(&hub, s).iter().any(|v| v["reason"] == BACKLOG)));
}

#[test]
fn json_string_content_len_matches_serde_json_exactly() {
    for byte in 0u8..=0x7f {
        let s = String::from(byte as char);
        let encoded = serde_json::to_string(&s).unwrap();
        assert_eq!(json_string_content_len(&s), encoded.len() - 2, "byte 0x{byte:02x}");
    }
    for sample in ["", "plain ascii", "line1\nline2\r\t\"\\/\x00\x08\x0c\x1f", "café ☃️ 🚀 日本語"] {
        let encoded = serde_json::to_string(sample).unwrap();
        assert_eq!(json_string_content_len(sample), encoded.len() - 2, "sample {sample:?}");
    }
}

#[test]
fn instance_event_raw_frame_matches_envelope_and_shares_arc_across_subscribers() {
    let hub = Hub::default();
    let (sub_a, sub_b) = (hub.subscribe(), hub.subscribe());
    let ws_id = Uuid::parse_str(WS).unwrap();
    let event = json!({
        "type": "session.text.delta",
        "data": {"sessionID": "ses_a", "assistantMessageID": "msg_1", "ordinal": 0, "delta": "hello\n\"world\""}
    });
    let raw = event.to_string();
    let expected_wire = json!({"type": "instance.event", "instanceId": ws_id, "event": &event}).to_string();

    hub.publish_instance_event(ws_id, &event, Some(&raw));
    let Next::Frame(frame_a) = hub.pop(&sub_a) else { panic!("expected frame for sub_a") };
    let Next::Frame(frame_b) = hub.pop(&sub_b) else { panic!("expected frame for sub_b") };
    assert_eq!(&*frame_a, expected_wire);
    assert!(frame_a.ptr_eq(&frame_b), "subscribers must share the same Arc<str> allocation");

    hub.publish_instance_event(ws_id, &event, None);
    let Next::Frame(no_raw) = hub.pop(&sub_a) else { panic!("expected frame without raw") };
    assert_eq!(&*no_raw, expected_wire);
    let _ = hub.pop(&sub_b);
    assert_eq!(hub.retained.load(Relaxed), 0);
}

#[test]
fn fold_burst_500_deltas_tracks_exact_bytes_and_timing() {
    const DELTAS: usize = 500;
    const ROUNDS: usize = 5;
    let ws_id = Uuid::parse_str(WS).unwrap();
    let payload = "token-abcdefghijklmnopqrstuvwxyz0123456789\n\"\\\t\x07é";
    let events: Vec<Value> = (0..DELTAS).map(|_| delta("ses_a", 0, payload)).collect();
    let raw_events: Vec<(Value, String)> = (0..DELTAS)
        .map(|_| {
            let ev = json!({"type":"session.text.delta","data":{"sessionID":"ses_a","assistantMessageID":"msg_1","ordinal":0,"delta":payload}});
            let raw = ev.to_string();
            (ev, raw)
        })
        .collect();

    let started = std::time::Instant::now();
    let mut last_bytes = 0usize;
    let mut last_folded_len = 0usize;
    for _ in 0..ROUNDS {
        let hub = Hub::default();
        let sub = hub.subscribe();
        for event in &events {
            hub.publish(event.clone());
        }
        {
            let q = sub.queue.lock().unwrap();
            assert_eq!(q.items.len(), 1, "all 500 deltas should fold into one item");
            last_bytes = q.items[0].bytes;
            last_folded_len = q.items[0].folded.as_ref().unwrap().to_string().len();
            assert_eq!(last_bytes, q.items[0].frame.text.len() + last_folded_len);
            assert_eq!(hub.retained.load(Relaxed), last_bytes);
        }
        let got = drain(&hub, &sub);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0]["event"]["data"]["delta"].as_str().unwrap(), payload.repeat(DELTAS));
        assert_eq!(hub.retained.load(Relaxed), 0);
    }
    let elapsed_publish = started.elapsed();

    let started_raw = std::time::Instant::now();
    for _ in 0..ROUNDS {
        let hub = Hub::default();
        let sub = hub.subscribe();
        for (ev, raw) in &raw_events {
            hub.publish_instance_event(ws_id, ev, Some(raw));
        }
        {
            let q = sub.queue.lock().unwrap();
            assert_eq!(q.items.len(), 1);
            let folded_len = q.items[0].folded.as_ref().unwrap().to_string().len();
            assert_eq!(q.items[0].bytes, q.items[0].frame.text.len() + folded_len);
            assert_eq!(hub.retained.load(Relaxed), q.items[0].bytes);
        }
        let got = drain(&hub, &sub);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0]["event"]["data"]["delta"].as_str().unwrap(), payload.repeat(DELTAS));
        assert_eq!(hub.retained.load(Relaxed), 0);
    }
    let elapsed_raw = started_raw.elapsed();

    // Verify FOLD_BYTES budget still splits folded items once the 64 KiB cap is reached.
    let hub = Hub::default();
    let sub = hub.subscribe();
    let chunk = "a".repeat(2048);
    let count = 40;
    for _ in 0..count {
        let ev = json!({"type":"session.text.delta","data":{"sessionID":"ses_a","assistantMessageID":"msg_1","ordinal":0,"delta":chunk}});
        let raw = ev.to_string();
        hub.publish_instance_event(ws_id, &ev, Some(&raw));
    }
    {
        let q = sub.queue.lock().unwrap();
        assert!(q.items.len() >= 2, "FOLD_BYTES cap must split oversized folded sequences");
        assert!(q.items.iter().all(|item| item.bytes <= FOLD_BYTES));
    }
    let split = drain(&hub, &sub);
    assert_eq!(text(&split, "ses_a"), chunk.repeat(count));
    assert_eq!(hub.retained.load(Relaxed), 0);

    // Verify exact byte accounting even when the first folded frame came from non-canonical spaced JSON.
    let spaced_raw = r#"{ "type" : "session.text.delta" , "data" : { "sessionID" : "ses_a" , "assistantMessageID" : "msg_1" , "ordinal" : 0 , "delta" : "first" } }"#;
    let spaced_ev: Value = serde_json::from_str(spaced_raw).unwrap();
    let next_ev = json!({"type":"session.text.delta","data":{"sessionID":"ses_a","assistantMessageID":"msg_1","ordinal":0,"delta":"-second\n"}});
    let next_raw = next_ev.to_string();
    hub.publish_instance_event(ws_id, &spaced_ev, Some(spaced_raw));
    hub.publish_instance_event(ws_id, &next_ev, Some(&next_raw));
    hub.publish_instance_event(ws_id, &next_ev, Some(&next_raw));
    {
        let q = sub.queue.lock().unwrap();
        assert_eq!(q.items.len(), 1);
        let actual_folded_len = q.items[0].folded.as_ref().unwrap().to_string().len();
        assert_eq!(q.items[0].bytes, q.items[0].frame.text.len() + actual_folded_len);
        assert_eq!(hub.retained.load(Relaxed), q.items[0].bytes);
    }
    assert_eq!(text(&drain(&hub, &sub), "ses_a"), "first-second\n-second\n");
    assert_eq!(hub.retained.load(Relaxed), 0);

    eprintln!(
        "hub fold burst: publish {ROUNDS}x{DELTAS} total={:.2}ms avg_per_500={:.2}ms | raw_instance_event total={:.2}ms avg_per_500={:.2}ms | item_bytes={last_bytes} folded_len={last_folded_len}",
        elapsed_publish.as_secs_f64() * 1000.0,
        elapsed_publish.as_secs_f64() * 1000.0 / ROUNDS as f64,
        elapsed_raw.as_secs_f64() * 1000.0,
        elapsed_raw.as_secs_f64() * 1000.0 / ROUNDS as f64,
    );
}

#[test]
fn multi_subscriber_fanout_shares_arc_scope_in_tails() {
    let hub = Hub::default();
    let sub1 = hub.subscribe();
    let sub2 = hub.subscribe();

    // Two distinct ordinals share the same session scope without folding, exercising both
    // initial insertion and in-place tail-index update across subscribers.
    hub.publish(delta("ses_shared", 0, "a"));
    hub.publish(delta("ses_shared", 1, "b"));

    let q1 = sub1.queue.lock().unwrap();
    let q2 = sub2.queue.lock().unwrap();
    assert_eq!(q1.items.len(), 2);
    assert_eq!(q2.items.len(), 2);
    let scope1 = q1.items.front().unwrap().frame.scope.as_ref().unwrap();
    let scope2 = q2.items.front().unwrap().frame.scope.as_ref().unwrap();
    assert!(Arc::ptr_eq(scope1, scope2));

    let (k1, idx1) = q1.tails.get_key_value(scope1).unwrap();
    let (k2, idx2) = q2.tails.get_key_value(scope2).unwrap();
    assert_eq!(*idx1, 1);
    assert_eq!(*idx2, 1);
    assert!(Arc::ptr_eq(k1, scope1), "sub1 tail key must retain first frame Arc<str> without cloning");
    assert!(Arc::ptr_eq(k2, scope1), "sub2 tail key must share the same Arc<str> allocation");
}
