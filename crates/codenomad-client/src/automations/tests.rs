use super::*;
use serde_json::json;

fn finished_rows(count: usize, output: &str) -> Value {
    let rows: Vec<_> = (0..count)
        .map(|i| {
            json!({
                "id": format!("aut_{i}"), "name": "Check", "status": "done",
                "trigger": {"type":"at", "at":"2026-12-01T10:00:00Z"}, "tz":"UTC",
                "action": {"type":"prompt", "prompt":"Check"}, "lastOutput": output,
                "runCount": 1, "createdAt": 1000, "updatedAt": 2000
            })
        })
        .collect();
    json!({"status":"ok","automations":rows})
}

#[test]
fn clear_done_never_gets_a_partial_count_from_a_successful_list() {
    let mut reply = finished_rows(513, "");
    assert_eq!(parse_list_response(&reply), ListOutcome::Unavailable);
    reply["automations"].as_array_mut().unwrap().pop();
    assert!(
        matches!(parse_list_response(&reply), ListOutcome::Ok { items, .. } if items.len() == 512)
    );
    reply["automations"][0]["id"] = Value::Null;
    assert_eq!(parse_list_response(&reply), ListOutcome::Unavailable);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn list_accepts_projected_outputs_between_two_and_four_mib() {
    let route = "GET /api/workspaces/workspace/sessions/session/automations HTTP/1.1";
    let reply = finished_rows(32, &"x".repeat(64 * 1024));
    let result =
        crate::timeline::tests::http_probe(vec![(route, None, reply, false)], async |b, _| {
            list(&b, &b.workspace, &b.session).await
        });
    assert!(matches!(result, ListOutcome::Ok { items, .. } if items.len() == 32));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn run_never_publishes_a_snapshot_for_a_different_automation() {
    let route =
        "POST /api/workspaces/workspace/sessions/session/automations/aut_target/run HTTP/1.1";
    let reply = json!({"status":"ok","automation":finished_rows(1, "")["automations"][0]});
    let result =
        crate::timeline::tests::http_probe(vec![(route, None, reply, false)], async |b, _| {
            mutate(&b, &b.workspace, &b.session, "aut_target", Action::Run).await
        });
    assert!(matches!(result, MutationOutcome::Error { .. }));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn clear_done_requires_a_confirmed_deletion_summary() {
    let route = "DELETE /api/workspaces/workspace/sessions/session/automations/done HTTP/1.1";
    for reply in [
        json!({"status":"error"}),
        json!({"status":"error","deleted":1,"failed":0}),
        json!({"status":"ok","deleted":1}),
        json!({"status":"ok","deleted":-1,"failed":0}),
    ] {
        let result =
            crate::timeline::tests::http_probe(vec![(route, None, reply, false)], async |b, _| {
                delete_done(&b, &b.workspace, &b.session, &["aut_1".into()]).await
            });
        assert!(
            matches!(result, DeleteDoneOutcome::Error { .. }),
            "{result:?}"
        );
    }
}

fn sample(id: &str, status: &str, due: Option<f64>, outcome: Option<&str>) -> SessionAutomation {
    parse_automation(&json!({
        "id": id,
        "name": format!("Task {id}"),
        "status": status,
        "trigger": { "type": "every", "every": "15 minutes" },
        "tz": "Europe/Paris",
        "action": { "type": "prompt", "prompt": "Ping", "target": { "subagent": "reviewer", "model": "google/gemini-helium" } },
        "timeout": "90 seconds",
        "runCount": 3,
        "nextDueAt": due,
        "lastOutcome": outcome,
        "createdAt": 1000.0,
        "updatedAt": 2000.0,
    }))
    .unwrap()
}

#[test]
fn parses_list_variants_and_sorts_like_solid() {
    assert_eq!(
        parse_list_response(&json!({ "status": "unsupported" })),
        ListOutcome::Unsupported
    );
    assert_eq!(
        parse_list_response(&json!({ "status": "unavailable" })),
        ListOutcome::Unavailable
    );
    let mut live = vec![
        sample("aut_paused", "paused", None, None),
        sample("aut_late", "active", Some(200.0), None),
        sample("aut_soon", "active", Some(100.0), None),
        sample("aut_fail", "active", Some(500.0), Some("failed")),
    ];
    sort_live(&mut live);
    let ids: Vec<&str> = live.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, vec!["aut_fail", "aut_soon", "aut_late", "aut_paused"]);
    assert_eq!(live[0].timeout.as_deref(), Some("90 seconds"));
    assert!(
        matches!(&live[0].action, AutomationAction::Prompt { target_model: Some(m), .. } if m == "google/gemini-helium")
    );
}

#[test]
fn model_included_matches_solid_missing_or_zero_cost() {
    let parsed = crate::agent_api::models(&json!({
        "data": [
            { "id": "sub-missing", "providerID": "agy-agent", "name": "Missing", "enabled": true },
            { "id": "sub-empty", "providerID": "agy-agent", "name": "Empty", "enabled": true, "cost": [] },
            { "id": "sub-zero", "providerID": "agy-agent", "name": "Zero", "enabled": true, "cost": [{"input": 0, "output": 0}] },
            { "id": "paid", "providerID": "anthropic", "name": "Paid", "enabled": true, "cost": [{"input": 3.0, "output": 15.0}] }
        ]
    }))
    .unwrap();
    let included_of = |id: &str| {
        parsed
            .iter()
            .find(|m| m.reference["id"] == id)
            .expect(id)
            .included
    };
    assert!(included_of("sub-missing"));
    assert!(included_of("sub-empty"));
    assert!(included_of("sub-zero"));
    assert!(!included_of("paid"));
}

#[test]
fn parses_float_run_count_from_json_number() {
    let float_count = json!({
        "id": "aut_float_1",
        "name": "Veille Rune Android",
        "status": "active",
        "tz": "Europe/Paris",
        "runCount": 363.0,
        "createdAt": 1_700_000_000_000.0,
        "updatedAt": 1_700_000_001_000.0,
        "trigger": { "type": "every", "every": "5 minutes" },
        "action": { "type": "prompt", "prompt": "Ping" }
    });
    let parsed = parse_automation(&float_count).expect("float runCount must parse");
    assert_eq!(parsed.run_count, 363);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn delete_done_uses_bulk_endpoint_and_falls_back_on_404() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut paths = Vec::new();
            for (status, body) in [
                ("200 OK", r#"{"status":"ok","deleted":3,"failed":0}"#),
                ("404 Not Found", r#"{"error":"not found"}"#),
                ("200 OK", r#"{"status":"ok"}"#),
                ("200 OK", r#"{"status":"ok"}"#),
                ("404 Not Found", r#"{"error":"not found"}"#),
                ("200 OK", r#"{"status":"#),
            ] {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap();
                let head = String::from_utf8_lossy(&buf[..n]);
                let first = head.lines().next().unwrap_or_default().to_owned();
                paths.push(first);
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
            paths
        });

        let backend = Backend::connect(&format!("http://{addr}/"), "").await.unwrap();
        let bulk = delete_done(&backend, "ws1", "ses1", &[]).await;
        assert_eq!(bulk, DeleteDoneOutcome::Ok { deleted: 3, failed: 0 });

        let fallback = delete_done(
            &backend,
            "ws1",
            "ses1",
            &["aut_d1".into(), "aut_d2".into()],
        )
        .await;
        assert_eq!(fallback, DeleteDoneOutcome::Ok { deleted: 2, failed: 0 });

        let incomplete = delete_done(&backend, "ws1", "ses1", &["aut_d3".into()]).await;
        let paths = server.await.unwrap();
        assert!(paths[0].starts_with("DELETE /api/workspaces/ws1/sessions/ses1/automations/done "));
        assert!(paths[1].starts_with("DELETE /api/workspaces/ws1/sessions/ses1/automations/done "));
        assert!(paths[2].starts_with("DELETE /api/workspaces/ws1/sessions/ses1/automations/aut_d1 "));
        assert!(paths[3].starts_with("DELETE /api/workspaces/ws1/sessions/ses1/automations/aut_d2 "));
        assert!(matches!(incomplete, DeleteDoneOutcome::Error { .. }), "{incomplete:?}");
    });
}

#[test]
fn parses_can_run_now_flag_with_false_default() {
    assert_eq!(
        parse_list_response(&json!({ "status": "ok", "automations": [] })),
        ListOutcome::Ok {
            items: Vec::new(),
            can_run_now: false,
            can_edit: false,
        }
    );
    assert_eq!(
        parse_list_response(&json!({
            "status": "ok", "automations": [], "canRunNow": true, "canEdit": true
        })),
        ListOutcome::Ok {
            items: Vec::new(),
            can_run_now: true,
            can_edit: true,
        }
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn run_action_posts_to_run_endpoint() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let n = sock.read(&mut buf).await.unwrap();
            let first = String::from_utf8_lossy(&buf[..n])
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned();
            let body = r#"{"status":"ok"}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
            first
        });
        let backend = Backend::connect(&format!("http://{addr}/"), "").await.unwrap();
        let outcome = mutate(&backend, "ws1", "ses1", "aut_run1", Action::Run).await;
        assert_eq!(outcome, MutationOutcome::Ok(None));
        let line = server.await.unwrap();
        assert!(line.starts_with("POST /api/workspaces/ws1/sessions/ses1/automations/aut_run1/run "));
    });
}
