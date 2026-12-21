use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use serde_json::json;

use crate::backend::Backend;
use crate::http::{authentication_expired, is_unauthorized};
use crate::settings::stats::{
    DAY, MAX_LIVE_MODELS, MAX_LIVE_TOOLS, MAX_SPAN_DAYS, MAX_STATS_BYTES, StatsError, StatsQuery,
    StatsScope, ToolMode, ToolTotals, Tools, fresh, fresh_filtered,
};

fn test_rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

struct MiniServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MiniServer {
    fn spawn(handler: impl Fn(String) -> (&'static str, String) + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let handler = Arc::new(handler);
        let handle = std::thread::spawn(move || {
            while !stop_flag.load(Ordering::SeqCst) {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                if stop_flag.load(Ordering::SeqCst) {
                    break;
                }
                let handler = handler.clone();
                std::thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("")
                        .to_owned();
                    let (status, body) = handler(path);
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                });
            }
        });
        Self {
            addr,
            stop,
            handle: Some(handle),
        }
    }

    fn base(&self) -> String {
        format!("http://{}", self.addr)
    }
}

impl Drop for MiniServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn sample_stats(from: u64, to: u64, tools: serde_json::Value) -> serde_json::Value {
    let tokens =
        json!({"input": 100, "output": 50, "reasoning": 0, "cache": {"read": 10, "write": 5}});
    json!({
        "range": {"from": from, "to": to},
        "sessions": 2,
        "subagents": 1,
        "prompts": 3,
        "steps": 4,
        "tokens": tokens,
        "cost": 0.42,
        "tools": tools,
        "activeDays": 1,
        "streak": 1,
        "models": [{
            "model": {"providerID": "anthropic", "id": "claude"},
            "steps": 4,
            "tokens": tokens,
            "cost": 0.42
        }],
        "activity": [{"date": "2026-12-21", "steps": 4}]
    })
}

#[test]
fn fresh_filtered_parses_project_detail_and_zero_summary_distinct_from_none() {
    let to = 1_800_000_000_000u64;
    let from = to - 10 * DAY;
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_srv = seen.clone();

    let server = MiniServer::spawn(move |path| {
        seen_srv.lock().unwrap().push(path.clone());
        if path.contains("scope=project") {
            let body = json!({
                "scope": "project",
                "projectId": "proj_123",
                "owner": "owner_1",
                "connection": "conn_1",
                "identity": "ident_1",
                "stats": sample_stats(from, to, json!({
                    "mode": "detail",
                    "totals": {"calls": 3, "succeeded": 2, "failed": 1, "unfinished": 0},
                    "usage": [
                        {"name": "read", "calls": 2, "succeeded": 2, "failed": 0, "unfinished": 0, "durationP50": 15.5},
                        {"name": "edit", "calls": 1, "succeeded": 0, "failed": 1, "unfinished": 0}
                    ]
                }))
            });
            ("200 OK", body.to_string())
        } else {
            let body = json!({
                "scope": "service",
                "owner": "owner_1",
                "connection": "conn_1",
                "stats": sample_stats(from, to, json!({
                    "mode": "summary",
                    "totals": {"calls": 0, "succeeded": 0, "failed": 0, "unfinished": 0}
                }))
            });
            ("200 OK", body.to_string())
        }
    });

    test_rt().block_on(async {
        let backend = Backend::unauthenticated(&server.base()).unwrap();
        let proj = fresh_filtered(
            &backend,
            "ws-1",
            "Europe/Paris",
            StatsQuery {
                from,
                to,
                scope: StatsScope::Project,
                tools: ToolMode::Detail,
            },
        )
        .await
        .unwrap();
        assert_eq!(proj.scope, StatsScope::Project);
        assert_eq!(proj.project_id.as_deref(), Some("proj_123"));
        assert_eq!(
            proj.stats.tools.as_ref().and_then(Tools::totals),
            Some(ToolTotals {
                calls: 3,
                succeeded: 2,
                failed: 1,
                unfinished: 0
            })
        );
        let usage = proj.stats.tools.as_ref().and_then(Tools::usage).unwrap();
        assert_eq!(usage.len(), 2);
        assert_eq!(usage[0].name, "read");
        assert_eq!(usage[0].duration_p50_ms, Some(15.5));
        assert_eq!(usage[1].name, "edit");
        assert_eq!(usage[1].duration_p50_ms, None);

        let zero = fresh_filtered(
            &backend,
            "ws-1",
            "UTC",
            StatsQuery {
                from,
                to,
                scope: StatsScope::Service,
                tools: ToolMode::Summary,
            },
        )
        .await
        .unwrap();
        assert_eq!(zero.scope, StatsScope::Service);
        assert_eq!(zero.project_id, None);
        assert_eq!(
            zero.stats.tools,
            Some(Tools::Summary {
                totals: ToolTotals {
                    calls: 0,
                    succeeded: 0,
                    failed: 0,
                    unfinished: 0
                }
            })
        );
    });

    let paths = seen.lock().unwrap();
    assert_eq!(paths.len(), 2);
    assert!(paths[0].contains("scope=project") && paths[0].contains("tools=detail"));
    assert!(!paths[0].contains("projectID") && !paths[0].contains("restorePeriod"));
    assert!(paths[1].contains("scope=service") && paths[1].contains("tools=summary"));
}

#[test]
fn fresh_filtered_validates_inputs_bounds_and_error_mappings() {
    let to = 1_800_000_000_000u64;
    let from = to - 7 * DAY;

    let server = MiniServer::spawn(move |path| {
        if path.contains("ws-unauth") {
            (
                "401 Unauthorized",
                json!({"error": "unauthorized"}).to_string(),
            )
        } else if path.contains("ws-global") {
            (
                "403 Forbidden",
                json!({"error": "shared global", "code": "global_scope_not_allowed"}).to_string(),
            )
        } else if path.contains("ws-missing") {
            (
                "404 Not Found",
                json!({"error": "Workspace not found"}).to_string(),
            )
        } else if path.contains("ws-large") {
            (
                "413 Payload Too Large",
                json!({"error": "too large", "code": "too_large"}).to_string(),
            )
        } else if path.contains("ws-unsupported") {
            (
                "501 Not Implemented",
                json!({"error": "unsupported", "code": "unsupported"}).to_string(),
            )
        } else if path.contains("ws-many-tools") {
            let rows: Vec<_> = (0..=MAX_LIVE_TOOLS)
                .map(|i| json!({"name": format!("t_{i}"), "calls": 1, "succeeded": 1, "failed": 0, "unfinished": 0}))
                .collect();
            let body = json!({
                "scope": "service",
                "owner": "o",
                "connection": "c",
                "stats": sample_stats(from, to, json!({
                    "mode": "detail",
                    "totals": {"calls": rows.len(), "succeeded": rows.len(), "failed": 0, "unfinished": 0},
                    "usage": rows
                }))
            });
            ("200 OK", body.to_string())
        } else {
            // Mismatched scope (service returned when project requested).
            let body = json!({
                "scope": "service",
                "owner": "o",
                "connection": "c",
                "stats": sample_stats(from, to, json!({"mode": "none"}))
            });
            ("200 OK", body.to_string())
        }
    });

    test_rt().block_on(async {
        let backend = Backend::unauthenticated(&server.base()).unwrap();

        // Client-side range guard (> 366 days).
        let err = fresh_filtered(
            &backend,
            "ws-1",
            "UTC",
            StatsQuery {
                from: to - MAX_SPAN_DAYS * DAY - 1,
                to,
                scope: StatsScope::Service,
                tools: ToolMode::None,
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(
            err.downcast_ref::<StatsError>(),
            Some(StatsError::InvalidRequest(_))
        ));

        let q = StatsQuery {
            from,
            to,
            scope: StatsScope::Project,
            tools: ToolMode::None,
        };

        let unauth = fresh_filtered(&backend, "ws-unauth", "UTC", q)
            .await
            .unwrap_err();
        assert_eq!(
            unauth.downcast_ref::<StatsError>(),
            Some(&StatsError::Unauthorized)
        );
        assert!(is_unauthorized(&unauth));
        assert!(authentication_expired(&unauth));

        let global = fresh_filtered(&backend, "ws-global", "UTC", q)
            .await
            .unwrap_err();
        assert_eq!(
            global.downcast_ref::<StatsError>(),
            Some(&StatsError::GlobalScopeNotAllowed)
        );

        let missing = fresh_filtered(&backend, "ws-missing", "UTC", q)
            .await
            .unwrap_err();
        assert_eq!(
            missing.downcast_ref::<StatsError>(),
            Some(&StatsError::WorkspaceUnavailable)
        );

        let large = fresh_filtered(&backend, "ws-large", "UTC", q)
            .await
            .unwrap_err();
        assert_eq!(
            large.downcast_ref::<StatsError>(),
            Some(&StatsError::TooLarge)
        );

        let unsup = fresh_filtered(&backend, "ws-unsupported", "UTC", q)
            .await
            .unwrap_err();
        assert_eq!(
            unsup.downcast_ref::<StatsError>(),
            Some(&StatsError::Unavailable)
        );

        let mismatched = fresh_filtered(&backend, "ws-mismatch", "UTC", q)
            .await
            .unwrap_err();
        assert_eq!(
            mismatched.downcast_ref::<StatsError>(),
            Some(&StatsError::UnexpectedResponse)
        );

        let many = fresh_filtered(
            &backend,
            "ws-many-tools",
            "UTC",
            StatsQuery {
                from,
                to,
                scope: StatsScope::Service,
                tools: ToolMode::Detail,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(
            many.downcast_ref::<StatsError>(),
            Some(&StatsError::TooLarge)
        );
    });
}

#[test]
fn fresh_maps_typed_errors_and_streaming_too_large() {
    let to = 1_800_000_000_000u64;
    let from = to - 7 * DAY;
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_srv = seen.clone();

    let server = MiniServer::spawn(move |path| {
        seen_srv.lock().unwrap().push(path.clone());
        if path.contains("ws-unauth") {
            (
                "401 Unauthorized",
                json!({"error": "unauthorized"}).to_string(),
            )
        } else if path.contains("ws-forbidden") {
            (
                "403 Forbidden",
                json!({"error": "Workspace connection changed"}).to_string(),
            )
        } else if path.contains("ws-missing") {
            (
                "404 Not Found",
                json!({"error": "Workspace not found"}).to_string(),
            )
        } else if path.contains("ws-413") {
            (
                "413 Payload Too Large",
                json!({"error": "too large", "code": "too_large"}).to_string(),
            )
        } else if path.contains("ws-501") {
            (
                "501 Not Implemented",
                json!({"error": "unsupported", "code": "unsupported"}).to_string(),
            )
        } else if path.contains("ws-503") {
            (
                "503 Service Unavailable",
                json!({"error": "unavailable"}).to_string(),
            )
        } else if path.contains("ws-stream-oversize") {
            ("200 OK", " ".repeat(MAX_STATS_BYTES + 8192))
        } else if path.contains("ws-many-models") {
            let tokens =
                json!({"input": 1, "output": 1, "reasoning": 0, "cache": {"read": 0, "write": 0}});
            let models: Vec<_> = (0..=MAX_LIVE_MODELS)
                .map(|i| {
                    json!({
                        "model": {"providerID": "p", "id": format!("m-{i}")},
                        "steps": 1,
                        "tokens": tokens,
                        "cost": 0.0
                    })
                })
                .collect();
            let mut stats = sample_stats(from, to, json!({"mode": "none"}));
            stats["models"] = json!(models);
            let body = json!({
                "scope": "service",
                "owner": "o",
                "connection": "c",
                "stats": stats
            });
            ("200 OK", body.to_string())
        } else if path.contains("ws-bad-range") {
            let body = json!({
                "scope": "service",
                "owner": "o",
                "connection": "c",
                "stats": sample_stats(from + 1, to + 1, json!({"mode": "none"}))
            });
            ("200 OK", body.to_string())
        } else {
            let body = json!({
                "scope": "service",
                "owner": "o",
                "connection": "c",
                "stats": sample_stats(from, to, json!({"mode": "none"}))
            });
            ("200 OK", body.to_string())
        }
    });

    test_rt().block_on(async {
        let backend = Backend::unauthenticated(&server.base()).unwrap();

        let ok = fresh(&backend, "ws-ok", "UTC", 7, to, true).await.unwrap();
        assert_eq!(ok.scope, StatsScope::Service);
        assert_eq!(ok.days(), 7);

        let unauth = fresh(&backend, "ws-unauth", "UTC", 7, to, false)
            .await
            .unwrap_err();
        assert_eq!(
            unauth.downcast_ref::<StatsError>(),
            Some(&StatsError::Unauthorized)
        );
        assert!(is_unauthorized(&unauth));
        assert!(authentication_expired(&unauth));

        assert!(matches!(
            fresh(&backend, "ws-forbidden", "UTC", 7, to, false)
                .await
                .unwrap_err()
                .downcast_ref::<StatsError>(),
            Some(StatsError::Forbidden(_))
        ));
        assert_eq!(
            fresh(&backend, "ws-missing", "UTC", 7, to, false)
                .await
                .unwrap_err()
                .downcast_ref::<StatsError>(),
            Some(&StatsError::WorkspaceUnavailable)
        );
        assert_eq!(
            fresh(&backend, "ws-413", "UTC", 7, to, false)
                .await
                .unwrap_err()
                .downcast_ref::<StatsError>(),
            Some(&StatsError::TooLarge)
        );
        assert_eq!(
            fresh(&backend, "ws-501", "UTC", 7, to, false)
                .await
                .unwrap_err()
                .downcast_ref::<StatsError>(),
            Some(&StatsError::Unavailable)
        );
        assert_eq!(
            fresh(&backend, "ws-503", "UTC", 7, to, false)
                .await
                .unwrap_err()
                .downcast_ref::<StatsError>(),
            Some(&StatsError::TemporaryUnavailable)
        );
        assert_eq!(
            fresh(&backend, "ws-stream-oversize", "UTC", 7, to, false)
                .await
                .unwrap_err()
                .downcast_ref::<StatsError>(),
            Some(&StatsError::TooLarge)
        );
        assert_eq!(
            fresh(&backend, "ws-many-models", "UTC", 7, to, false)
                .await
                .unwrap_err()
                .downcast_ref::<StatsError>(),
            Some(&StatsError::TooLarge)
        );
        assert_eq!(
            fresh(&backend, "ws-bad-range", "UTC", 7, to, false)
                .await
                .unwrap_err()
                .downcast_ref::<StatsError>(),
            Some(&StatsError::UnexpectedResponse)
        );
    });

    let paths = seen.lock().unwrap();
    assert!(paths[0].contains("restorePeriod=true"));
    assert!(!paths[0].contains("scope=") && !paths[0].contains("tools="));
}
