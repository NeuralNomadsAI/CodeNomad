use std::sync::atomic::AtomicUsize;

use super::super::tunnel::{OpenRequest, open_opentunnel};
use super::*;

#[tokio::test]
async fn opentunnel_adapter_rejects_invalid_api_url_and_surfaces_ready_fatal_attach_error() {
    // 1. Invalid, non-HTTP, and non-origin API URLs fail cleanly without panicking or leaking secrets.
    for raw in [
        "not a valid url",
        "mailto:user@example.com",
        "file:///tmp/api",
        "https://user:supersecret@api.example",
        "https://api.example/extra/path",
        "https://api.example?q=1",
        "https://api.example#frag",
    ] {
        let bad = open_opentunnel(
            OpenRequest {
                route: "codenomad-test".into(),
                target: "127.0.0.1:9".into(),
                api: Some(raw.into()),
                on_origin: Arc::new(|_| {}),
                cancel: CancellationToken::new(),
            },
            None,
        )
        .await;
        let bad_err = bad.err().expect("invalid URL must error").message;
        assert!(bad_err.contains("Invalid CODENOMAD_REMOTE_CONTROL_API URL"), "{raw}: {bad_err}");
        assert!(!bad_err.contains("supersecret"), "error must never echo raw credentials");
    }

    // Verify shared_storage_from matches @opentunnel/client across platforms:
    // XDG_DATA_HOME wins; on Windows USERPROFILE wins over HOME (matching Node os.homedir()).
    let xdg_root = super::super::tunnel::shared_storage_from(
        Some(PathBuf::from("/custom-xdg")),
        Some(PathBuf::from("/some-home")),
        Some(PathBuf::from("C:\\Users\\WinUser")),
    );
    assert_eq!(xdg_root.root(), PathBuf::from("/custom-xdg").join("opentunnel"));
    let home_root = super::super::tunnel::shared_storage_from(
        None,
        Some(PathBuf::from("/posix-home")),
        Some(PathBuf::from("C:\\Users\\WinUser")),
    );
    #[cfg(windows)]
    assert_eq!(home_root.root(), PathBuf::from("C:\\Users\\WinUser").join(".local").join("share").join("opentunnel"));
    #[cfg(not(windows))]
    assert_eq!(home_root.root(), PathBuf::from("/posix-home").join(".local").join("share").join("opentunnel"));

    // Also verify Route::from keeps proxy_protocol disabled.
    let route = opentunnel::Route::from("127.0.0.1:12345");
    assert!(route.proxy_protocol.is_none());

    // 2. Real opentunnel v0.7.0 Client + Tunnel::ready() against a loopback mock OpenTunnel API
    // & RFC 6455 WebSocket bridge:
    //   (a) Fatal attach_error surfaces immediately from Tunnel::ready() without waiting for cancel.
    //   (b) Attached session connects cleanly and close() awaits actual bridge socket teardown.
    let dir = crate::shared::test_dir("rc-opentunnel-ready");
    let storage = opentunnel::Storage::at(dir.clone());
    let cert = rcgen::generate_simple_self_signed(vec!["*.mock.opentunnel.test".to_owned()]).unwrap();
    let identity = opentunnel::Identity {
        id: "tun_mock".into(),
        hostname: "mock.opentunnel.test".into(),
        token: "tok_mock".into(),
        private_key: cert.signing_key.serialize_pem(),
        certificate: cert.cert.pem(),
        chain: String::new(),
        certificate_expiry: "2099-01-01T00:00:00Z".into(),
    };
    storage.save("default", &identity).unwrap();

    // (a) Fatal attach_error("bad_token")
    let (fatal_addr, fatal_server, _) =
        spawn_mock_bridge(identity.certificate.clone(), MockBridgeMode::FatalAttach).await;
    let origin_seen = Arc::new(Mutex::new(None));
    let origin_ref = origin_seen.clone();
    let fatal_res = open_opentunnel(
        OpenRequest {
            route: "codenomad-test01".into(),
            target: "127.0.0.1:12345".into(),
            api: Some(format!("http://{fatal_addr}")),
            on_origin: Arc::new(move |url| {
                *origin_ref.lock().unwrap() = Some(url);
            }),
            cancel: CancellationToken::new(),
        },
        Some(storage.clone()),
    )
    .await;
    let fatal_err = fatal_res.err().expect("fatal attach must fail via Tunnel::ready()");
    assert!(fatal_err.message.contains("bad_token"), "expected bad_token attach error, got: {fatal_err:?}");
    assert!(fatal_err.close_confirmed);
    assert_eq!(origin_seen.lock().unwrap().as_deref(), Some("https://codenomad-test01.mock.opentunnel.test"));
    fatal_server.abort();

    // (b) Successful attach + verified bridge close on session.close().await
    let (ok_addr, ok_server, bridge_closed) =
        spawn_mock_bridge(identity.certificate.clone(), MockBridgeMode::Attach("codenomad-test01".into())).await;
    let session = open_opentunnel(
        OpenRequest {
            route: "codenomad-test01".into(),
            target: "127.0.0.1:12345".into(),
            api: Some(format!("http://{ok_addr}")),
            on_origin: Arc::new(|_| {}),
            cancel: CancellationToken::new(),
        },
        Some(storage),
    )
    .await
    .expect("real opentunnel adapter must attach to mock bridge");
    assert_eq!(session.state(), TunnelState::Connected);
    assert_eq!(session.hostname(), "codenomad-test01.mock.opentunnel.test");
    assert!(!bridge_closed.load(Ordering::SeqCst));
    assert!(session.close().await);
    // Wait briefly for the loopback TCP FIN to be observed by the mock bridge task.
    for _ in 0..50 {
        if bridge_closed.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(bridge_closed.load(Ordering::SeqCst), "session.close() must tear down the bridge connection");
    ok_server.abort();

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn disabling_previews_disconnects_live_remote_websocket_of_local_preview() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let dir = crate::shared::test_dir("rc-preview-ws-cutoff");
    let app = build_test_app(&dir, vec![], false);
    app.remote_control.set_opener(Arc::new(|req: OpenRequest| {
        Box::pin(async move {
            let (tunnel, _) = FakeTunnel::live(&req.route);
            (req.on_origin)(tunnel.url.clone());
            Ok(tunnel as Arc<dyn TunnelSession>)
        })
    }));
    let (sc, started) = response_json(start_route(State(app.clone())).await).await;
    assert_eq!(sc, Status::OK);
    let remote_url = started["status"]["remoteUrl"].as_str().unwrap().to_owned();
    let host = remote_url.strip_prefix("https://").unwrap().to_owned();
    let ingress_port = app.remote_control.ingress_port().unwrap();

    // Upstream WebSocket echo server accepting multiple sequential/concurrent connections.
    let ws_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_port = ws_listener.local_addr().unwrap().port();
    let upstream_closed_count = Arc::new(AtomicUsize::new(0));
    let upstream_closed_c = upstream_closed_count.clone();
    let upstream_task = tokio::spawn(async move {
        while let Ok((mut sock, _)) = ws_listener.accept().await {
            let closed_c = upstream_closed_c.clone();
            tokio::spawn(async move {
                let req = read_http_head(&mut sock).await;
                let key = header_value(&req, "sec-websocket-key").unwrap_or_default();
                let accept = ws_accept_key(&key);
                let resp = format!(
                    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
                );
                if sock.write_all(resp.as_bytes()).await.is_err() {
                    return;
                }
                while let Ok(payload) = read_ws_frame(&mut sock).await {
                    if write_ws_text(&mut sock, &String::from_utf8_lossy(&payload)).await.is_err() {
                        break;
                    }
                }
                closed_c.fetch_add(1, Ordering::SeqCst);
            });
        }
    });

    // Register a locally-created preview (source_device = None) pointing to ws_port.
    let local_router = crate::previews::routes().with_state(app.clone());
    let local_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local_addr = local_listener.local_addr().unwrap();
    let local_server = tokio::spawn(async move {
        let _ = axum::serve(local_listener, local_router).await;
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let created: Value = client
        .post(format!("http://{local_addr}/api/previews"))
        .json(&json!({ "sessionId": "s1", "url": format!("http://127.0.0.1:{ws_port}/ws") }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let proxy_url = created["proxyUrl"].as_str().unwrap();

    // Closing a local preview WebSocket must NOT cancel the shared preview token.
    for msg in ["local-1", "local-2"] {
        let mut local_ws = tokio::net::TcpStream::connect(local_addr).await.unwrap();
        let req = format!(
            "GET {proxy_url} HTTP/1.1\r\nHost: {local_addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        local_ws.write_all(req.as_bytes()).await.unwrap();
        let head = read_http_head(&mut local_ws).await;
        assert!(head.starts_with("HTTP/1.1 101 "), "local preview WS {msg} failed: {head}");
        write_ws_masked_text(&mut local_ws, msg).await.unwrap();
        let echoed = tokio::time::timeout(Duration::from_secs(2), read_ws_frame(&mut local_ws)).await.unwrap().unwrap();
        assert_eq!(echoed, msg.as_bytes());
        drop(local_ws);
    }

    // Closing a remote preview WebSocket must also leave the preview usable for reconnects.
    {
        let mut first = tokio::net::TcpStream::connect(("127.0.0.1", ingress_port)).await.unwrap();
        let upgrade_req = format!(
            "GET {proxy_url} HTTP/1.1\r\nHost: {host}\r\nOrigin: {remote_url}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        first.write_all(upgrade_req.as_bytes()).await.unwrap();
        let head = read_http_head(&mut first).await;
        assert!(head.starts_with("HTTP/1.1 101 "), "first remote preview WS failed: {head}");
        write_ws_masked_text(&mut first, "remote-1").await.unwrap();
        let echoed = tokio::time::timeout(Duration::from_secs(2), read_ws_frame(&mut first)).await.unwrap().unwrap();
        assert_eq!(echoed, b"remote-1");
        drop(first);
    }
    for _ in 0..50 {
        if upstream_closed_count.load(Ordering::SeqCst) >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Open a second remote preview WebSocket on the same preview, verify frames, then disable previews.
    let mut peer = tokio::net::TcpStream::connect(("127.0.0.1", ingress_port)).await.unwrap();
    let upgrade_req = format!(
        "GET {proxy_url} HTTP/1.1\r\nHost: {host}\r\nOrigin: {remote_url}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    peer.write_all(upgrade_req.as_bytes()).await.unwrap();
    let head = read_http_head(&mut peer).await;
    assert!(head.starts_with("HTTP/1.1 101 "), "expected 101 Switching Protocols, got: {head}");

    // Prove the upgraded WebSocket actually carries frames before previews are disabled!
    write_ws_masked_text(&mut peer, "ping-before-disable").await.unwrap();
    let echoed = tokio::time::timeout(Duration::from_secs(2), read_ws_frame(&mut peer)).await.unwrap().unwrap();
    assert_eq!(echoed, b"ping-before-disable", "upgraded preview WebSocket must remain open after 101");
    let before_disable = upstream_closed_count.load(Ordering::SeqCst);

    // Disable previews via PUT /api/remote-control/previews -> must cut BOTH client and upstream!
    let (pv_code, _) = response_json(
        auth::devices::set_previews(State(app.clone()), Bytes::from_static(br#"{"enabled":false}"#)).await,
    )
    .await;
    assert_eq!(pv_code, Status::OK);

    let mut drain = [0u8; 32];
    let eof = tokio::time::timeout(Duration::from_secs(2), peer.read(&mut drain)).await.unwrap().unwrap();
    assert_eq!(eof, 0, "remote preview WebSocket must close when previews are disabled");
    for _ in 0..50 {
        if upstream_closed_count.load(Ordering::SeqCst) > before_disable {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        upstream_closed_count.load(Ordering::SeqCst) > before_disable,
        "upstream WebSocket must also observe closure"
    );

    app.remote_control.shutdown(&app).await;
    upstream_task.abort();
    local_server.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

enum MockBridgeMode {
    FatalAttach,
    Attach(String),
}

async fn spawn_mock_bridge(
    cert_pem: String,
    mode: MockBridgeMode,
) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>, Arc<AtomicBool>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let closed = Arc::new(AtomicBool::new(false));
    let closed_c = closed.clone();
    let mode = Arc::new(mode);
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            let cert_pem = cert_pem.clone();
            let mode = mode.clone();
            let closed_c = closed_c.clone();
            tokio::spawn(async move {
                let req = read_http_head(&mut sock).await;
                let first_line = req.lines().next().unwrap_or("");
                if first_line.contains("/certificate") {
                    let body = serde_json::to_string(&json!({
                        "id": "cert_mock",
                        "state": {
                            "type": "ready",
                            "certificate": cert_pem,
                            "chain": "",
                            "expiry": "2099-01-01T00:00:00Z"
                        }
                    }))
                    .unwrap();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                } else if first_line.contains("/connect") {
                    let key = header_value(&req, "sec-websocket-key").unwrap_or_default();
                    let accept = ws_accept_key(&key);
                    let resp = format!(
                        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\nSec-WebSocket-Protocol: opentunnel\r\n\r\n"
                    );
                    if sock.write_all(resp.as_bytes()).await.is_err() {
                        return;
                    }
                    // Read client's attach frame (masked WebSocket text frame).
                    let _ = read_ws_frame(&mut sock).await;
                    match &*mode {
                        MockBridgeMode::FatalAttach => {
                            let msg = r#"{"type":"attach_error","code":"bad_token"}"#;
                            let _ = write_ws_text(&mut sock, msg).await;
                            let _ = sock.shutdown().await;
                        }
                        MockBridgeMode::Attach(route) => {
                            let msg = serde_json::to_string(&json!({
                                "type": "attached",
                                "session": "ses_mock",
                                "routes": [route],
                                "heartbeat_ms": 15000,
                                "idle_timeout_ms": 45000
                            }))
                            .unwrap();
                            let _ = write_ws_text(&mut sock, &msg).await;
                            // Wait until client closes the WebSocket / TCP stream.
                            let mut buf = [0u8; 64];
                            loop {
                                match sock.read(&mut buf).await {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) if n >= 2 && (buf[0] & 0x0f) == 0x8 => {
                                        // Echo close frame and exit.
                                        let _ = sock.write_all(&[0x88, 0x00]).await;
                                        break;
                                    }
                                    Ok(_) => {}
                                }
                            }
                            closed_c.store(true, Ordering::SeqCst);
                        }
                    }
                }
            });
        }
    });
    (addr, task, closed)
}

async fn read_http_head(sock: &mut tokio::net::TcpStream) -> String {
    use tokio::io::AsyncReadExt;
    let mut data = Vec::new();
    let mut buf = [0u8; 1024];
    while !data.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = sock.read(&mut buf).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        data.extend_from_slice(&buf[..n]);
        if data.len() > 16_384 {
            break;
        }
    }
    String::from_utf8_lossy(&data).into_owned()
}

fn header_value(head: &str, name: &str) -> Option<String> {
    head.lines().skip(1).find_map(|line| {
        let (k, v) = line.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_owned())
    })
}

async fn read_ws_frame(sock: &mut tokio::net::TcpStream) -> std::io::Result<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let mut hdr = [0u8; 2];
    sock.read_exact(&mut hdr).await?;
    let masked = (hdr[1] & 0x80) != 0;
    let len_byte = (hdr[1] & 0x7f) as u64;
    let len = if len_byte == 126 {
        let mut b = [0u8; 2];
        sock.read_exact(&mut b).await?;
        u16::from_be_bytes(b) as usize
    } else if len_byte == 127 {
        let mut b = [0u8; 8];
        sock.read_exact(&mut b).await?;
        u64::from_be_bytes(b) as usize
    } else {
        len_byte as usize
    };
    let mut mask = [0u8; 4];
    if masked {
        sock.read_exact(&mut mask).await?;
    }
    let mut payload = vec![0u8; len];
    sock.read_exact(&mut payload).await?;
    if masked {
        for (i, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask[i % 4];
        }
    }
    Ok(payload)
}

async fn write_ws_text(sock: &mut tokio::net::TcpStream, text: &str) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let bytes = text.as_bytes();
    let mut frame = Vec::with_capacity(bytes.len() + 4);
    frame.push(0x81);
    if bytes.len() < 126 {
        frame.push(bytes.len() as u8);
    } else {
        frame.push(126);
        frame.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    }
    frame.extend_from_slice(bytes);
    sock.write_all(&frame).await
}

async fn write_ws_masked_text(sock: &mut tokio::net::TcpStream, text: &str) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let bytes = text.as_bytes();
    let mask = [0x37u8, 0xfa, 0x21, 0x3d];
    let mut frame = Vec::with_capacity(bytes.len() + 8);
    frame.push(0x81);
    frame.push(0x80 | (bytes.len() as u8));
    frame.extend_from_slice(&mask);
    for (i, &b) in bytes.iter().enumerate() {
        frame.push(b ^ mask[i % 4]);
    }
    sock.write_all(&frame).await
}

fn ws_accept_key(client_key: &str) -> String {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let input = format!("{client_key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    STANDARD.encode(sha1(input.as_bytes()))
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64) * 8;
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}
