use super::*;
use std::io::{BufRead, Read, Write};
use tokio::net::TcpListener;
const LOOPBACK: std::net::Ipv4Addr = std::net::Ipv4Addr::LOCALHOST;

#[test]
fn profile_values_cannot_inject_options_or_forwarding_syntax() {
    let url = Url::parse("https://[::1]:9443").unwrap();
    for host in ["dev", "user@dev-lab", "ssh://dev:2200", "ssh://user@[::1]:44", "user@::1"] {
        let argv = args(host, &url).unwrap();
        assert_eq!(&argv[argv.len() - 3..], ["[::1]:9443", "--", host]);
        assert!(argv.iter().any(|arg| arg == "StrictHostKeyChecking=yes"));
        assert!(argv.iter().any(|arg| arg == "ExitOnForwardFailure=yes"));
    }
    for host in [
        "",
        "-F",
        " -F",
        "example\n-o",
        "alice@-proxy",
        "bad;cmd",
        "a,b",
        "alice@a@b",
        "ssh://h:0",
        "ssh://h:99999",
        "ssh://h/option",
        "ssh://user:p@h",
        "ssh://h?opt",
        "a%h",
        "with\"quotes",
    ] {
        assert_eq!(args(host, &url), Err(Error::Invalid), "{host:?}");
    }
    for target in ["http://some,host", "http://foo!bar", "http://127.0.0.1:0"] {
        assert_eq!(args("dev", &Url::parse(target).unwrap()), Err(Error::Invalid));
    }
}

pub(in crate::previews) fn fake(target: Url, mode: &'static str) -> Tunnel {
    fixture(target, mode, None)
}

pub(in crate::previews) fn fixture(target: Url, mode: &'static str, address: Option<std::net::SocketAddr>) -> Tunnel {
    Tunnel::spawn("fixture".to_owned(), target, move |_| {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--ignored", "--exact", "previews::ssh::tests::openssh_fixture_child", "--nocapture"]);
        command.env("CN_SSH_FIXTURE_MODE", mode);
        if let Some(address) = address {
            command.env("CN_SSH_FIXTURE_ADDRESS", address.to_string());
        }
        Ok(command)
    })
}

// The same test binary stands in for OpenSSH on Windows and Unix; no daemon or shell is needed.
#[test]
#[ignore = "subprocess fixture"]
fn openssh_fixture_child() {
    let Ok(mode) = std::env::var("CN_SSH_FIXTURE_MODE") else { return };
    match mode.as_str() {
        "key" => {
            eprintln!("Host key verification failed.");
            return;
        }
        "auth" => {
            eprintln!("fixture: Permission denied (publickey).");
            return;
        }
        _ => {}
    }
    println!("CN_SSH_FIXTURE_STDOUT");
    std::io::stdout().flush().unwrap();
    eprintln!("debug1: Server host key: ssh-ed25519 SHA256:fixture");
    eprintln!("debug2: channel 0: open confirm rwindow 1");
    if mode == "exit" {
        return;
    }
    if let Ok(address) = std::env::var("CN_SSH_FIXTURE_ADDRESS") {
        let mut upstream = std::net::TcpStream::connect(address).unwrap();
        let mut to_upstream = upstream.try_clone().unwrap();
        let upload = std::thread::spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin().lock(), &mut to_upstream);
            let _ = to_upstream.shutdown(std::net::Shutdown::Write);
        });
        let mut output = std::io::stdout().lock();
        let mut bytes = [0; 8192];
        while let Ok(size) = upstream.read(&mut bytes) {
            if size == 0 || output.write_all(&bytes[..size]).and_then(|_| output.flush()).is_err() {
                break;
            }
        }
        let _ = upload.join();
        return;
    }
    let mut reader = std::io::stdin().lock();
    let mut stream = std::io::stdout().lock();
    loop {
        let mut request = Vec::new();
        while let Ok(size) = reader.read_until(b'\n', &mut request) {
            if size == 0 {
                return;
            }
            if request.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let placement = b"x-codenomad-session-placement: 1";
        let placed = request.starts_with(b"GET /workspaces/fixture/instance/api/session/ses_1 ")
            && request.windows(placement.len()).any(|part| part.eq_ignore_ascii_case(placement));
        let session = b"cookie: codenomad_session=synthetic-fixture";
        let authenticated =
            mode != "legacy" || request.windows(session.len()).any(|part| part.eq_ignore_ascii_case(session));
        let refused_login = mode == "legacy" && request.starts_with(b"POST /api/auth/login ");
        let refused = refused_login || request.starts_with(b"GET /api/meta ") && !authenticated;
        let channel = b"x-codenomad-preview-channel: 1";
        let held = request.starts_with(b"GET /api/native-browser/holds/")
            && request.windows(channel.len()).any(|part| part.eq_ignore_ascii_case(channel));
        let body = if placed {
            r#"{"data":{"id":"ses_1"},"placement":{"directory":"/fixture"}}"#
        } else if held {
            "held"
        } else if request.starts_with(b"GET /api/auth/status ") {
            if authenticated { r#"{"authenticated":true}"# } else { r#"{"authenticated":false}"# }
        } else if refused {
            r#"{"error":"auth"}"#
        } else if request.starts_with(b"GET /api/meta ") {
            if mode == "replacement" {
                r#"{"serverId":"different","capabilities":[]}"#
            } else {
                r#"{"serverId":"fake-ssh","capabilities":[]}"#
            }
        } else if request.starts_with(b"GET /api/filesystem ") {
            r#"{"path":"/","absolute":"/","folders":[],"files":[]}"#
        } else if request.starts_with(b"GET /api/storage/state/ui ") {
            r#"{"recentFolders":[]}"#
        } else if request.starts_with(b"GET /api/storage/config/server ") {
            r#"{"memoryEnabled":true,"logLevel":"INFO"}"#
        } else if request
            .starts_with(b"GET /workspaces/fixture/instance/api/experimental/session/ses_1/instructions/entries ")
        {
            r#"{"data":[{"key":"codenomad.memory","value":"fixture memory"},{"key":"codenomad.voice-mode","value":"fixture voice"}]}"#
        } else if request.starts_with(b"GET /api/workspaces ") {
            "[]"
        } else if request
            .windows(b"host: far.example:9987".len())
            .any(|part| part.eq_ignore_ascii_case(b"host: far.example:9987"))
        {
            "saved-host"
        } else {
            "unexpected-target"
        };
        write!(
            stream,
            "HTTP/1.1 {}\r\nContent-Type: application/json\r\n{}Content-Length: {}\r\n\r\n{body}",
            if refused { "401 Unauthorized" } else { "200 OK" },
            if placed {
                "X-CodeNomad-History-Placement: fixture\r\n"
            } else if refused_login || request.starts_with(b"GET /close ") {
                "Connection: close\r\n"
            } else {
                ""
            },
            body.len()
        )
        .unwrap();
        stream.flush().unwrap();
        if refused_login {
            return;
        }
    }
}

#[tokio::test]
async fn forward_preserves_declared_host_and_closes_its_listener() {
    let target = Url::parse("http://far.example:9987").unwrap();
    let tunnel = fake(target.clone(), "ready");
    let client = tunnel.attach(reqwest::Client::builder().no_proxy()).await.unwrap();
    assert_eq!(client.get(target.clone()).send().await.unwrap().text().await.unwrap(), "saved-host");
    tunnel.until.cancel();
    tokio::time::timeout(Duration::from_secs(8), tunnel.closed()).await.unwrap();
    assert!(client.get(target).send().await.is_err());
}

#[tokio::test]
async fn a_credential_transport_cannot_reconnect_after_the_attested_socket_closes() {
    let target = Url::parse("http://far.example:9987").unwrap();
    let tunnel = fake(target.clone(), "ready");
    let client = tunnel.attach_once(reqwest::Client::builder().no_proxy().http1_only()).await.unwrap();
    assert_eq!(client.get(target.join("/close").unwrap()).send().await.unwrap().text().await.unwrap(), "saved-host");
    assert!(client.get(target).send().await.is_err());
    tunnel.until.cancel();
    tunnel.closed().await;
}

#[tokio::test]
async fn ssh_preserves_verification_and_sni_for_the_declared_tls_host() {
    let cert = rcgen::generate_simple_self_signed(vec!["far.example".to_owned(), "::1".to_owned()]).unwrap();
    let tls = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.cert.der().clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into(),
        )
        .unwrap();
    let tls = tokio_rustls::TlsAcceptor::from(Arc::new(tls));
    let upstream = TcpListener::bind((LOOPBACK, 0)).await.unwrap();
    let address = upstream.local_addr().unwrap();
    let tls_server = tokio::spawn(async move {
        while let Ok((socket, _)) = upstream.accept().await {
            let tls = tls.clone();
            tokio::spawn(async move {
                let Ok(mut socket) = tls.accept(socket).await else { return };
                let name = socket.get_ref().1.server_name().map(str::to_owned);
                let mut headers = Vec::new();
                while let Ok(byte) = socket.read_u8().await {
                    headers.push(byte);
                    if headers.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                if headers.windows(b"host: [::1]:8443".len()).any(|part| part.eq_ignore_ascii_case(b"host: [::1]:8443"))
                {
                    assert!(name.is_none());
                } else {
                    assert_eq!(name.as_deref(), Some("far.example"));
                }
                let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").await;
                let _ = socket.shutdown().await;
            });
        }
    });
    let target = Url::parse("https://far.example:8443").unwrap();
    let tunnel = fixture(target.clone(), "ready", Some(address));
    let builder = || {
        reqwest::Client::builder()
            .no_proxy()
            .add_root_certificate(reqwest::Certificate::from_pem(cert.cert.pem().as_bytes()).unwrap())
    };
    let client = tunnel.attach(builder()).await.unwrap();
    assert_eq!(client.get(target).send().await.unwrap().text().await.unwrap(), "ok");
    assert!(client.get("https://different.example:8443").send().await.is_err());
    let ipv6 = Url::parse("https://[::1]:8443").unwrap();
    let ipv6_tunnel = fixture(ipv6.clone(), "ready", Some(address));
    let client6 = ipv6_tunnel.attach(builder()).await.unwrap();
    assert_eq!(client6.get(ipv6).send().await.unwrap().text().await.unwrap(), "ok");
    ipv6_tunnel.until.cancel();
    ipv6_tunnel.closed().await;
    tunnel.until.cancel();
    tunnel.closed().await;
    tls_server.abort();
}

#[tokio::test]
async fn openssh_exit_failures_have_stable_codes() {
    for (mode, expected) in [("key", "ssh_host_key"), ("auth", "ssh_auth")] {
        let tunnel = fake(Url::parse("http://target.invalid").unwrap(), mode);
        assert_eq!(tunnel.attach(reqwest::Client::builder()).await.unwrap_err().code(), expected);
    }
    let tunnel = Tunnel::spawn("fixture".into(), Url::parse("http://target.invalid").unwrap(), |_| {
        Ok(Command::new("codenomad-missing-ssh-fixture"))
    });
    assert_eq!(tunnel.attach(reqwest::Client::builder()).await.unwrap_err().code(), "ssh_unavailable");
}
