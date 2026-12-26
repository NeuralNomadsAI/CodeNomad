use super::*;
use codenomad_client::backend::Backend;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

/// Budget for the poll loops below. This is a hang guard, not a latency
/// assertion: each stage normally finishes in milliseconds, but on a
/// loaded shared builder a stage can legitimately take far longer in
/// elapsed time. A tight iteration budget flakes there; a genuinely
/// stuck fixture still panics, just later.
const FIXTURE_DEADLINE: Duration = Duration::from_secs(30);

struct HttpRequest {
    first: String,
    body: Value,
    stream: TcpStream,
}

impl HttpRequest {
    async fn read(listener: &TcpListener) -> Self {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut raw = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            let n = stream.read(&mut chunk).await.unwrap();
            assert!(n > 0);
            raw.extend_from_slice(&chunk[..n]);
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
        let first = head.lines().next().unwrap_or_default().to_owned();
        let content_len = head
            .lines()
            .find_map(|line| {
                let (name, val) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| val.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        while raw.len() < header_end + content_len {
            let n = stream.read(&mut chunk).await.unwrap();
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&chunk[..n]);
        }
        let body = if content_len > 0 {
            serde_json::from_slice(&raw[header_end..header_end + content_len])
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        Self {
            first,
            body,
            stream,
        }
    }

    async fn reply(mut self, status: u16, body: Value) {
        let payload = body.to_string();
        let reason = match status {
            200 => "OK",
            _ => "ERR",
        };
        let response = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        );
        self.stream.write_all(response.as_bytes()).await.unwrap();
    }
}

#[test]
fn saved_selection_passes_none_version_and_supersedes_late_validation() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let backend = Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
            .await
            .unwrap();
        let wake: rune::Waker = Arc::new(|| {});
        let mut prefs = Preferences::default();
        prefs.bind(Some(backend));
        prefs.show_opencode();

        let mut server_doc = json!({ "logLevel": "INFO", "opencodeBinary": "opencode2" });
        let mut state_doc = json!({
            "opencodeBinaries": [
                { "path": "/saved/opencode2", "version": "2.3.1", "lastUsed": 10 }
            ]
        });

        // Hydrate Preferences snapshots through real loopback reads.
        let deadline = Instant::now() + FIXTURE_DEADLINE;
        while Instant::now() < deadline {
            prefs.poll();
            let mut handled = 0usize;
            while let Ok(req) =
                timeout(Duration::from_millis(50), HttpRequest::read(&listener)).await
            {
                handled += 1;
                match req.first.as_str() {
                    "GET /api/meta HTTP/1.1" => req.reply(200, json!({"version": "1.0.0"})).await,
                    "GET /api/storage/config/ui?authoritative=1 HTTP/1.1" => {
                        req.reply(200, json!({})).await;
                    }
                    "GET /api/storage/config/server?authoritative=1 HTTP/1.1" => {
                        req.reply(200, server_doc.clone()).await;
                    }
                    "GET /api/storage/state/ui?authoritative=1 HTTP/1.1" => {
                        req.reply(200, state_doc.clone()).await;
                    }
                    other => panic!("unexpected setup request: {other}"),
                }
            }
            if handled == 0 && prefs.opencode_binary_available() {
                break;
            }
        }
        assert!(prefs.opencode_binary_available());

        let status = OpenCodeStatus {
            current: Some("2.3.1".into()),
            running: None,
            minimum: None,
            recommended: None,
            latest: None,
            update_available: false,
            check_failed: false,
            state: "ready",
            restart: None,
            can_upgrade: false,
            legacy_replacement: None,
            needs_shared_installation: false,
            foreign_installation: false,
            has_installation_source: true,
            binary_path: None,
        };
        let mut exec = State::default();
        exec.poll(&mut prefs, &wake, Some(&status));
        assert!(exec.bg_flight.is_none());
        // Put a different locally cached version to prove ordinary saved selection does not
        // overwrite the persisted version with a cached one (passes None instead).
        exec.versions
            .insert("/saved/opencode2".into(), "9.9.9".into());

        // Start custom binary validation; hold the HTTP response open.
        exec.custom_path = TextEdit::new("/custom/late");
        exec.submit_custom(&prefs, Some(wake.clone()));
        assert!(exec.submit_flight.is_some());
        let late_validation_req = timeout(FIXTURE_DEADLINE, HttpRequest::read(&listener))
            .await
            .expect("validate-binary request");
        assert_eq!(
            late_validation_req.first,
            "POST /api/storage/binaries/validate HTTP/1.1"
        );
        assert_eq!(late_validation_req.body["path"], "/custom/late");

        // User selects a saved binary while custom validation is still in flight.
        assert!(exec.select_saved(&mut prefs, "/saved/opencode2"));
        assert!(
            exec.submit_flight.is_none(),
            "selecting a saved binary must cancel in-flight custom validation"
        );

        // Complete the saved selection PATCHes and verify persisted version "2.3.1" was kept.
        let mut saw_binaries_patch = false;
        let deadline = Instant::now() + FIXTURE_DEADLINE;
        while Instant::now() < deadline {
            prefs.poll();
            let mut handled = 0usize;
            while let Ok(req) =
                timeout(Duration::from_millis(50), HttpRequest::read(&listener)).await
            {
                handled += 1;
                match req.first.as_str() {
                    "GET /api/storage/state/ui?authoritative=1 HTTP/1.1" => {
                        req.reply(200, state_doc.clone()).await;
                    }
                    "POST /api/storage/binaries/validate HTTP/1.1" => {
                        assert_eq!(req.body["path"], "/saved/opencode2");
                        req.reply(200, json!({"valid": true, "version": "2.3.1"}))
                            .await;
                    }
                    "PATCH /api/storage/config/server HTTP/1.1" => {
                        assert_eq!(req.body["opencodeBinary"], "/saved/opencode2");
                        server_doc["opencodeBinary"] = req.body["opencodeBinary"].clone();
                        req.reply(200, server_doc.clone()).await;
                    }
                    "PATCH /api/storage/state/ui HTTP/1.1" => {
                        saw_binaries_patch = true;
                        let saved_entry = &req.body["opencodeBinaries"][0];
                        assert_eq!(saved_entry["path"], "/saved/opencode2");
                        assert_eq!(
                            saved_entry["version"], "2.3.1",
                            "ordinary saved selection must pass None and preserve persisted version"
                        );
                        state_doc["opencodeBinaries"] = req.body["opencodeBinaries"].clone();
                        req.reply(200, state_doc.clone()).await;
                    }
                    other => panic!("unexpected selection request: {other}"),
                }
            }
            if handled == 0 && !prefs.opencode_binary_pending() {
                break;
            }
        }
        assert!(saw_binaries_patch);
        assert_eq!(prefs.opencode_binary().as_deref(), Some("/saved/opencode2"));
        exec.poll(&mut prefs, &wake, None);

        // Even if the late validation response completes now, it must never overwrite the newer
        // selection (both through the cancelled channel and via stale intent/epoch fencing).
        late_validation_req
            .reply(200, json!({"valid": true, "version": "2.5.0"}))
            .await;
        let (tx_stale, rx_stale) = bounded(1);
        let (cancel_stale, _cancelled) = bounded(1);
        tx_stale
            .try_send(Ok(BinaryValidation {
                valid: true,
                version: Some("2.5.0".into()),
                error: None,
                v2_required: false,
            }))
            .unwrap();
        let current_epoch = exec.transport_epoch.unwrap();
        exec.submit_flight = Some(SubmitFlight {
            path: "/custom/late".into(),
            intent: exec.selection_intent.wrapping_sub(1),
            transport_epoch: current_epoch,
            _cancel: cancel_stale,
            rx: rx_stale,
        });
        exec.poll(&mut prefs, &wake, None);
        assert_eq!(prefs.opencode_binary().as_deref(), Some("/saved/opencode2"));
        assert!(!prefs.opencode_binary_pending());
        assert!(exec.submit_flight.is_none());

        // A stale transport epoch also prevents a pre-drop validation from applying.
        let (tx_epoch, rx_epoch) = bounded(1);
        let (cancel_epoch, _cancelled_epoch) = bounded(1);
        tx_epoch
            .try_send(Ok(BinaryValidation {
                valid: true,
                version: Some("2.5.0".into()),
                error: None,
                v2_required: false,
            }))
            .unwrap();
        exec.submit_flight = Some(SubmitFlight {
            path: "/custom/pre-drop".into(),
            intent: exec.selection_intent,
            transport_epoch: current_epoch.wrapping_sub(1),
            _cancel: cancel_epoch,
            rx: rx_epoch,
        });
        exec.poll(&mut prefs, &wake, None);
        assert_eq!(prefs.opencode_binary().as_deref(), Some("/saved/opencode2"));
        assert!(!prefs.opencode_binary_pending());
    });
}
