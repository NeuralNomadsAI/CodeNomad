use super::*;

async fn port_server(meta: Value, config: Arc<Mutex<Value>>) -> MockServer {
    MockServer::start(move |method, path, body| {
        let value = match (method, path) {
            ("GET", "/api/remote-control/status") => {
                json!({"manageable": true, "enabled": false, "state": "stopped"})
            }
            ("GET", "/api/remote-control/devices") => json!({"devices": []}),
            ("GET", "/api/meta") => meta.clone(),
            ("GET", "/api/auth/status") => json!({"authenticated": false}),
            ("GET", "/api/storage/config/server?authoritative=1") => {
                let doc = config.lock().unwrap();
                if doc.is_null() {
                    return (
                        500,
                        "application/json",
                        json!({"error":"unreadable"}).to_string(),
                    );
                }
                doc.clone()
            }
            ("PATCH", "/api/storage/config/server") => {
                let patch: Value = serde_json::from_str(body).unwrap();
                let mut doc = config.lock().unwrap();
                doc["httpsPort"] = patch["httpsPort"].clone();
                doc.clone()
            }
            _ => return (404, "application/json", "{}".into()),
        };
        (200, "application/json", value.to_string())
    })
    .await
}

#[test]
fn direct_https_port_shares_one_confirmation_and_write_with_listening_mode() {
    platform::block_on(async {
        let server = port_server(
            json!({"listeningMode":"all","localRequest":true,"remotePort":9898,"remotePortLocked":false}),
            Arc::new(Mutex::new(json!({"listeningMode":"all"}))),
        ).await;
        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "port-load", |h| h.remote.direct.meta_loaded()).await;
        let edit = |rt: &mut Runtime<Harness>, port: &str| {
            rt.update(|s, _| s.remote.direct.port_input = TextEdit::new(port));
            rt.frame(0.02);
            click(rt, "remote-https-port-save");
        };
        edit(&mut rt, "9898");
        assert!(rt.find("remote-listening-confirm").is_none());
        edit(&mut rt, "443");
        assert!(find_text(&rt.accessibility_json(), "1024 and 65535"));
        assert!(rt.find("remote-listening-confirm").is_none());

        edit(&mut rt, "8443");
        assert!(find_text(&rt.accessibility_json(), "paired again"));
        click(&mut rt, "remote-listening-confirm-cancel");
        click(&mut rt, "remote-listening-mode-switch");
        assert!(!find_text(&rt.accessibility_json(), "paired again"));
        click(&mut rt, "remote-listening-confirm-cancel");
        click(&mut rt, "remote-https-port-save");
        assert!(find_text(&rt.accessibility_json(), "paired again"));
        click(&mut rt, "remote-listening-confirm-apply");
        pump(&mut rt, "port-saved", |h| {
            h.remote.direct.restart_notice_shown()
        })
        .await;
        assert!(find_text(
            &rt.accessibility_json(),
            "Restart the app to apply the change."
        ));

        edit(&mut rt, "");
        click(&mut rt, "remote-listening-confirm-apply");
        pump(&mut rt, "port-cleared", |h| h.remote.direct.change_idle()).await;
        assert!(!rt.state.remote.direct.restart_notice_shown());
        let patches: Vec<Value> = server
            .log
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p, _)| m == "PATCH" && p == "/api/storage/config/server")
            .map(|(_, _, b)| serde_json::from_str(b).unwrap())
            .collect();
        assert_eq!(
            patches,
            vec![json!({"httpsPort": 8443}), json!({"httpsPort": null})]
        );
    });
}

#[test]
fn direct_https_fallback_keeps_the_saved_port_on_failed_reopen() {
    platform::block_on(async {
        let config = Arc::new(Mutex::new(json!({"listeningMode":"all","httpsPort":8443})));
        let server = port_server(
            json!({"listeningMode":"all","localRequest":true,"remotePort":54321,
                   "remotePortLocked":false,"remotePortFallbackFrom":8443}),
            config.clone(),
        )
        .await;
        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "fallback-load", |h| h.remote.direct.meta_loaded()).await;
        assert!(find_text(
            &rt.accessibility_json(),
            "Port 8443 was unavailable; using 54321."
        ));
        assert!(!rt.state.remote.direct.restart_notice_shown());
        assert_eq!(rt.state.remote.direct.port_input.text, "8443");
        *config.lock().unwrap() = Value::Null;
        rt.update(|s, _| s.remote.direct.close());
        rt.frame(0.02);
        pump(&mut rt, "reopen-failed-config", |h| {
            h.remote.direct.meta_loaded()
        })
        .await;
        assert_eq!(rt.state.remote.direct.port_input.text, "8443");
    });
}

#[test]
fn startup_override_disables_port_edits() {
    platform::block_on(async {
        let server = port_server(
            json!({"listeningMode":"all","listeningLocked":true,"localRequest":true,
                   "remotePort":9443,"remotePortLocked":true}),
            Arc::new(Mutex::new(Value::Null)),
        )
        .await;
        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "locked-load", |h| h.remote.direct.meta_loaded()).await;
        assert!(rt.find("remote-https-port-locked-info").is_some());
        assert_eq!(rt.state.remote.direct.port_input.text, "9443");
        assert!(
            !server
                .log
                .lock()
                .unwrap()
                .iter()
                .any(|(_, p, _)| p.starts_with("/api/storage/config/server"))
        );
        click(&mut rt, "remote-https-port-save");
        assert!(rt.find("remote-listening-confirm").is_none());
    });
}
