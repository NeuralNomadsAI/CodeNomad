use super::*;
use std::io::{BufReader, Cursor};

#[test]
fn bounded_protocol_drains_oversized_lines_and_preserves_utf8() {
    let mut bytes = vec![b'x'; protocol::MAX_LINE + 1];
    bytes.extend_from_slice(b"CODENOMAD_BOOTSTRAP_TOKEN:discard\n");
    bytes.extend_from_slice("é🙂\nCODENOMAD_BOOTSTRAP_TOKEN:private\n".as_bytes());
    let mut lines = Vec::new();
    protocol::pump(BufReader::with_capacity(2, Cursor::new(bytes)), |line| {
        lines.push(line.map(str::to_owned))
    })
    .unwrap();
    assert_eq!(
        lines,
        [
            None,
            Some("é🙂".into()),
            Some("CODENOMAD_BOOTSTRAP_TOKEN:private".into())
        ]
    );
}

#[test]
fn local_readiness_refuses_foreign_and_credential_endpoints() {
    for url in [
        "https://127.0.0.1:1234",
        "http://localhost:1234",
        "http://127.0.0.1:1234/path",
        "http://user:secret@127.0.0.1:1234",
        "http://127.0.0.1:1234/?token=secret",
    ] {
        assert!(!protocol::loopback_url(url));
    }
    assert!(matches!(
        protocol::classify("Local Connection URL : http://127.0.0.1:1234"),
        protocol::Line::Ready(_)
    ));
}

#[test]
fn native_capability_denial_correlates_without_reflecting_params() {
    let line = r#"CODENOMAD_NATIVE_REQUEST:{"v":1,"id":"owned-request","method":"developer.unsupported","params":{"password":"SECRET"},"deadline":9999999999999}"#;
    let protocol::Line::Native {
        response, expires, ..
    } = protocol::classify(line)
    else {
        panic!("Expected explicit native response")
    };
    assert!(!response.contains("SECRET"));
    assert!(expires > Instant::now());
    let value: serde_json::Value = serde_json::from_str(
        response
            .trim()
            .strip_prefix("CODENOMAD_NATIVE_RESPONSE:")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(value["v"], 1);
    assert_eq!(value["id"], "owned-request");
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "native_error");
}

#[test]
fn developer_automation_methods_classify_and_fence_expiry() {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let future_deadline = now_ms + 30_000;
    for method in [
        "developer.targets",
        "developer.status",
        "developer.execute",
        "developer.restartScope",
        "developer.reconnect",
        "preview.targets",
        "preview.hold",
    ] {
        let line = format!(
            r#"CODENOMAD_NATIVE_REQUEST:{{"v":1,"id":"dev-1","method":"{method}","params":{{"secret":"DO_NOT_REFLECT"}},"deadline":{future_deadline}}}"#
        );
        assert!(matches!(
            protocol::classify(&line),
            protocol::Line::NativeDeveloper { ref id, method: ref m, deadline, .. }
                if id == "dev-1" && m == method && deadline == future_deadline
        ));
    }

    let expired = r#"CODENOMAD_NATIVE_REQUEST:{"v":1,"id":"dev-exp","method":"developer.execute","params":{"secret":"TOP_SECRET"},"deadline":1}"#;
    let protocol::Line::Native { response, .. } = protocol::classify(expired) else {
        panic!("Expected immediate expiry refusal");
    };
    assert!(!response.contains("TOP_SECRET"));
    let parsed: serde_json::Value = serde_json::from_str(
        response
            .trim()
            .strip_prefix("CODENOMAD_NATIVE_RESPONSE:")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(parsed["ok"], false);
    assert_eq!(
        parsed["error"]["message"],
        "Native request expired before execution"
    );
}

#[test]
fn managed_session_reply_classification_validates_id_and_token() {
    let id = "9d754f99-0b08-44d0-a99c-0d6c95229647";
    let token = "abcdefghijklmnopqrstuvwxyz0123456789-_ABCDE";
    assert_eq!(token.len(), 43);
    assert!(matches!(
        protocol::classify(&format!("CODENOMAD_MANAGED_SESSION:{id} {token}")),
        protocol::Line::ManagedSession { id: ref parsed_id, session: Some(ref parsed) }
            if parsed_id == id && parsed == token
    ));
    assert!(matches!(
        protocol::classify(&format!("CODENOMAD_MANAGED_SESSION:{id} -")),
        protocol::Line::ManagedSession { id: ref parsed_id, session: None } if parsed_id == id
    ));
    for bad in [
        format!("CODENOMAD_MANAGED_SESSION:{id} short"),
        format!("CODENOMAD_MANAGED_SESSION:{id} {token}extra"),
        format!("CODENOMAD_MANAGED_SESSION:{id} {token} "),
        format!("CODENOMAD_MANAGED_SESSION:bad-id {token}"),
        format!("CODENOMAD_MANAGED_SESSION:------------------------------------ {token}"),
        format!(
            "CODENOMAD_MANAGED_SESSION:{} {token}",
            id.to_ascii_uppercase()
        ),
        format!("CODENOMAD_MANAGED_SESSION:{id} {token} trailing"),
    ] {
        assert!(
            matches!(protocol::classify(&bad), protocol::Line::Diagnostic),
            "{bad:?}"
        );
    }
    let mut pumped = Vec::new();
    protocol::pump(
        BufReader::new(Cursor::new(format!(
            "CODENOMAD_MANAGED_SESSION:{id} {token} \r\nCODENOMAD_MANAGED_SESSION:{id} {token}"
        ))),
        |line| pumped.push(line.map(str::to_owned)),
    )
    .unwrap();
    assert_eq!(
        pumped,
        [Some(format!("CODENOMAD_MANAGED_SESSION:{id} {token} "))],
        "trailing spaces stay intact and unterminated EOF lines are discarded"
    );
    assert_eq!(
        protocol::renew_command(id),
        format!("codenomad:renew-session {id}\n")
    );
}

#[test]
fn renewal_pipe_ignores_unrelated_uuid_wakes_on_eof_and_skips_expired_writes() {
    let id = "9d754f99-0b08-44d0-a99c-0d6c95229647";
    let wrong_id = "11111111-2222-4333-8444-555555555555";
    let token = "abcdefghijklmnopqrstuvwxyz0123456789-_ABCDE";

    // 1. Writer skips an already-expired or superseded renewal command without writing to stdin.
    let (writer_tx, writer_rx) = mpsc::sync_channel::<Control>(4);
    let shutdown = Arc::new(AtomicBool::new(false));
    let authority = Arc::new(AtomicU64::new(1));
    let pending = Arc::new(Mutex::new(None::<PendingRenewal>));
    let captured = Arc::new(Mutex::new(Vec::<u8>::new()));
    struct SharedBuf(Arc<Mutex<Vec<u8>>>);
    impl Write for SharedBuf {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    writer_tx
        .send(Control::RenewSession {
            id: id.into(),
            command: protocol::renew_command(id),
            deadline: Instant::now() - Duration::from_millis(1),
        })
        .unwrap();
    drop(writer_tx);
    write_control_loop(
        SharedBuf(captured.clone()),
        writer_rx,
        shutdown.clone(),
        authority.clone(),
        1,
        pending.clone(),
        Arc::new(Mutex::new(None)),
    );
    assert!(
        captured.lock().unwrap().is_empty(),
        "expired or cleared renewal command must not be written to stdin"
    );

    // 1b. Pending close reason is flushed ahead of codenomad:shutdown; absent reason sends only shutdown.
    for (detail, expected) in [
        (
            Some("cause=close_requested focused=false"),
            "codenomad:close-reason cause=close_requested focused=false\ncodenomad:shutdown\n",
        ),
        (None, "codenomad:shutdown\n"),
    ] {
        let (_tx, rx) = mpsc::sync_channel::<Control>(2);
        let written = Arc::new(Mutex::new(Vec::<u8>::new()));
        let reason = Arc::new(Mutex::new(detail.map(protocol::close_reason_command)));
        write_control_loop(
            SharedBuf(written.clone()),
            rx,
            Arc::new(AtomicBool::new(true)),
            Arc::new(AtomicU64::new(1)),
            1,
            Arc::new(Mutex::new(None)),
            reason,
        );
        assert_eq!(
            String::from_utf8(written.lock().unwrap().clone()).unwrap(),
            expected
        );
    }

    // 1c. A close reason stored right before shutdown (between the initial drain and the shutdown
    // check) is still flushed ahead of codenomad:shutdown.
    {
        let (_tx, rx) = mpsc::sync_channel::<Control>(2);
        let written = Arc::new(Mutex::new(Vec::<u8>::new()));
        let shutdown_flag = Arc::new(AtomicBool::new(false));
        let reason = Arc::new(Mutex::new(Some(protocol::close_reason_command(
            "cause=menu_close",
        ))));
        struct RaceHookBuf {
            out: Arc<Mutex<Vec<u8>>>,
            reason: Arc<Mutex<Option<String>>>,
            shutdown: Arc<AtomicBool>,
            injected: bool,
        }
        impl Write for RaceHookBuf {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.out.lock().unwrap().extend_from_slice(buf);
                if !self.injected {
                    self.injected = true;
                    *self.reason.lock().unwrap() =
                        Some(protocol::close_reason_command("cause=session_end"));
                    self.shutdown.store(true, Ordering::SeqCst);
                }
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        write_control_loop(
            RaceHookBuf {
                out: written.clone(),
                reason: reason.clone(),
                shutdown: shutdown_flag.clone(),
                injected: false,
            },
            rx,
            shutdown_flag,
            Arc::new(AtomicU64::new(1)),
            1,
            Arc::new(Mutex::new(None)),
            reason,
        );
        assert_eq!(
            String::from_utf8(written.lock().unwrap().clone()).unwrap(),
            "codenomad:close-reason cause=menu_close\ncodenomad:close-reason cause=session_end\ncodenomad:shutdown\n"
        );
    }

    // 1d. close_reason_command strips control characters and truncates by UTF-8 bytes on char boundaries.
    assert_eq!(
        protocol::close_reason_command("cause=file_quit\r\n\x07\t\0ok"),
        "codenomad:close-reason cause=file_quitok\n"
    );
    let multibyte = "é".repeat(200);
    let framed = protocol::close_reason_command(&multibyte);
    let payload = framed
        .strip_prefix(protocol::CLOSE_REASON_PREFIX)
        .and_then(|s| s.strip_suffix('\n'))
        .expect("framed close-reason command");
    assert_eq!(payload.len(), protocol::MAX_CLOSE_REASON_BYTES);
    assert_eq!(payload, "é".repeat(128));
    let boundary = format!("a{}", "€".repeat(100));
    let framed_boundary = protocol::close_reason_command(&boundary);
    let payload_boundary = framed_boundary
        .strip_prefix(protocol::CLOSE_REASON_PREFIX)
        .and_then(|s| s.strip_suffix('\n'))
        .expect("framed close-reason boundary command");
    assert_eq!(payload_boundary.len(), 1 + 85 * 3);
    assert!(payload_boundary.len() <= protocol::MAX_CLOSE_REASON_BYTES);

    // 2. Unrelated valid UUID is ignored; matching UUID resolves the pending wait.
    let (writer_tx, writer_rx) = mpsc::sync_channel::<Control>(4);
    let pending = Arc::new(Mutex::new(None::<PendingRenewal>));
    let stdout_closed = Arc::new(AtomicBool::new(false));
    let cancel = Arc::new(AtomicBool::new(false));
    let pending_reader = pending.clone();
    let responder = thread::spawn(move || {
        let Ok(Control::RenewSession { id: sent_id, .. }) = writer_rx.recv() else {
            return;
        };
        assert_eq!(sent_id, id);
        for line in [
            format!("CODENOMAD_MANAGED_SESSION:{wrong_id} -"),
            format!("CODENOMAD_MANAGED_SESSION:{id} {token}"),
        ] {
            if let protocol::Line::ManagedSession { id, session } = protocol::classify(&line) {
                let mut guard = pending_reader.lock().unwrap();
                if guard.as_ref().is_some_and(|req| req.id == id)
                    && let Some(req) = guard.take()
                {
                    let _ = req.reply.try_send(session);
                }
            }
        }
    });
    let outcome = request_managed_session(
        &pending,
        &writer_tx,
        &stdout_closed,
        &cancel,
        || true,
        id.into(),
        Instant::now() + Duration::from_secs(2),
    );
    responder.join().unwrap();
    assert_eq!(outcome, RenewalWait::Token(token.into()));

    // 3. Stdout EOF wakes the pending renewal wait immediately with Denied.
    let (writer_tx, writer_rx) = mpsc::sync_channel::<Control>(4);
    let pending = Arc::new(Mutex::new(None::<PendingRenewal>));
    let stdout_closed = Arc::new(AtomicBool::new(false));
    let eof_flag = stdout_closed.clone();
    let eof_pending = pending.clone();
    let eof_thread = thread::spawn(move || {
        let _ = writer_rx.recv();
        eof_flag.store(true, Ordering::SeqCst);
        eof_pending.lock().unwrap().take();
    });
    let started = Instant::now();
    let outcome = request_managed_session(
        &pending,
        &writer_tx,
        &stdout_closed,
        &cancel,
        || true,
        id.into(),
        Instant::now() + Duration::from_secs(3),
    );
    eof_thread.join().unwrap();
    assert_eq!(outcome, RenewalWait::Denied);
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "stdout EOF must wake pending renewal without waiting for the 3s timeout"
    );
}
