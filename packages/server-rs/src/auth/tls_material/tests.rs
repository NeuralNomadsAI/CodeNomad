use std::sync::Arc;

use axum::{Router, http::header};
use codenomad_client::{backend::Backend, pairing::parse_pairing_link};
use codenomad_tls_pin::{TlsPin, is_pin_mismatch};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::auth::tls::Listener;

fn settings(dir: &Path, sans: &str) -> Settings {
    Settings {
        bind: crate::host::Bind { ip: [127, 0, 0, 1].into(), port: 0, fallback: false },
        name: "localhost".into(),
        dir: dir.to_path_buf(),
        files: Default::default(),
        sans: sans.into(),
    }
}

fn read(dir: &Path, name: &str) -> String {
    fs::read_to_string(dir.join(name)).unwrap()
}

fn keys(dir: &Path) -> (String, String) {
    (read(dir, "ca-key.pem"), read(dir, "server-key.pem"))
}

/// Replaces the leaf with one of the same key ending in `days`, or ended for negative ones.
fn sign_leaf(dir: &Path, days: i64) -> String {
    let key = |name| KeyPair::from_pem(&read(dir, name)).unwrap();
    let issuer = Issuer::from_ca_cert_pem(&read(dir, "ca-cert.pem"), key("ca-key.pem")).unwrap();
    let names = vec!["localhost".to_owned(), "127.0.0.1".to_owned()];
    let mut leaf = params(names, "localhost", days).unwrap();
    leaf.not_before = leaf.not_after - time::Duration::days(30);
    let pem = leaf.signed_by(&key("server-key.pem"), &issuer).unwrap().pem();
    fs::write(dir.join("server-cert.pem"), &pem).unwrap();
    pem
}

fn pin_of(pem: &str) -> TlsPin {
    TlsPin::try_from(format!("{:x}", Sha256::digest(leaf(pem).unwrap().as_ref()))).unwrap()
}

fn serial(pem: &str) -> Vec<u8> {
    x509_parser::parse_x509_certificate(&leaf(pem).unwrap()).unwrap().1.raw_serial().to_vec()
}

/// The leaf shown to a client holding `pin`, an application (no ALPN) or a browser; `None` when the
/// pin refuses it.
async fn shown(listener: &Listener, pin: &TlsPin, browser: bool) -> Option<CertificateDer<'static>> {
    let mut config = pin.client_config();
    if browser {
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
    }
    let address = listener.socket.local_addr().unwrap();
    let server = async {
        let (socket, _) = listener.socket.accept().await.unwrap();
        let _ = listener.acceptor.accept(socket).await;
    };
    let client = async {
        let socket = TcpStream::connect(address).await.unwrap();
        TlsConnector::from(Arc::new(config)).connect("localhost".try_into().unwrap(), socket).await
    };
    match tokio::join!(server, client).1 {
        Ok(stream) => Some(stream.get_ref().1.peer_certificates().unwrap()[0].clone().into_owned()),
        Err(error) => {
            assert!(is_pin_mismatch(&error), "{error}");
            None
        }
    }
}

/// The pin a pairing link carries is that of the leaf applications are shown.
async fn link_pin(listener: &Listener) -> String {
    let pin = listener.pairing_pin().unwrap().0;
    let leaf = shown(listener, &TlsPin::try_from(pin.clone()).unwrap(), false).await.unwrap();
    assert_eq!(format!("{:x}", Sha256::digest(leaf.as_ref())), pin);
    pin
}

#[tokio::test]
async fn renewal_keeps_the_keys_and_what_paired_applications_know() {
    let dir = crate::shared::test_dir("tls-renewal");
    material(&settings(&dir, "")).unwrap();
    for name in ["ca-key.pem", "server-key.pem"] {
        assert!(read(&dir, name).starts_with("-----BEGIN RSA PRIVATE KEY-----\n"));
    }
    let kept = keys(&dir);
    let listener = Listener::open(settings(&dir, ""), &[]).await.unwrap();
    assert_eq!(link_pin(&listener).await, pin_of(&read(&dir, "server-cert.pem")).as_str());
    // An installed leaf near its end, paired before applications stored the key.
    let former = sign_leaf(&dir, 2);
    let paired = pin_of(&former);

    let listener = Listener::open(settings(&dir, ""), &[]).await.unwrap();
    let renewed = read(&dir, "server-cert.pem");
    assert_eq!(keys(&dir), kept);
    assert!(fresh(&renewed, LEAF_DAYS - 1, &["localhost".into()]));
    assert!(!fresh(&renewed, 825, &[]), "Safari's limit");
    assert_eq!(link_pin(&listener).await, paired.as_str());

    // Not learned yet: shown the leaf it knows, whatever its date, and learns the key from it.
    assert_eq!(shown(&listener, &paired, false).await, Some(leaf(&former).unwrap()));
    assert_eq!(paired.key(), codenomad_tls_pin::key_of(&leaf(&renewed).unwrap()));
    // Learned: the long leaf is the same server. Without the key it is not.
    assert_eq!(shown(&listener, &paired, true).await, Some(leaf(&renewed).unwrap()));
    assert_eq!(shown(&listener, &pin_of(&former), true).await, None);

    // New names make a new leaf under the same keys; applications keep theirs.
    let listener = Listener::open(settings(&dir, "extra.example"), &[]).await.unwrap();
    assert_eq!(keys(&dir), kept);
    assert!(fresh(&read(&dir, "server-cert.pem"), LEAF_DAYS - 1, &["extra.example".into()]));
    assert_ne!(serial(&read(&dir, "server-cert.pem")), serial(&renewed));
    assert_eq!(link_pin(&listener).await, paired.as_str());

    // Deleting the key is the deliberate renewal: another key, refused until paired again.
    fs::remove_file(dir.join("server-key.pem")).unwrap();
    let listener = Listener::open(settings(&dir, ""), &[]).await.unwrap();
    assert_ne!(keys(&dir).1, kept.1);
    assert_eq!(link_pin(&listener).await, pin_of(&read(&dir, "server-cert.pem")).as_str());
    assert_eq!(shown(&listener, &paired, false).await, None);
    assert_eq!(shown(&listener, &paired, true).await, None);
    let _ = fs::remove_dir_all(dir);
}

#[tokio::test]
async fn after_a_renewal_the_application_and_a_browser_both_connect() {
    let dir = crate::shared::test_dir("tls-clients");
    material(&settings(&dir, "")).unwrap();
    // What the application paired with, since expired.
    let former = sign_leaf(&dir, -1);
    let listener = Listener::open(settings(&dir, ""), &[]).await.unwrap();
    let origin = listener.origin.clone();
    let pin = listener.pairing_pin().unwrap().0;
    assert_eq!(pin, pin_of(&former).as_str());
    let reply = [(header::SET_COOKIE, "__Host-codenomad_device=renewal_test_token")];
    let router = Router::new().fallback(move || async move { reply });
    let clients = async {
        let link = format!("{origin}/remote-pair#code&tlsPin={pin}");
        let link = parse_pairing_link(&link).unwrap();
        Backend::pair(&link).await.unwrap();
        assert!(link.tls_pin.unwrap().key().is_some());

        // As a browser: it offers ALPN and checks dates and names against the authority.
        let authority = reqwest::Certificate::from_pem(read(&dir, "ca-cert.pem").as_bytes()).unwrap();
        let browser = reqwest::Client::builder().no_proxy().add_root_certificate(authority).tls_info(true);
        let response = browser.build().unwrap().get(&origin).send().await.unwrap();
        let shown = response.extensions().get::<reqwest::tls::TlsInfo>().unwrap().peer_certificate().unwrap();
        assert_eq!(shown, leaf(&read(&dir, "server-cert.pem")).unwrap().as_ref());
    };
    tokio::select! {
        _ = listener.serve(router, CancellationToken::new()) => panic!("The listener stopped"),
        () = clients => {}
    }
    let _ = fs::remove_dir_all(dir);
}

#[tokio::test]
async fn the_pinned_leaf_corrects_a_wrong_recalled_key() {
    let (dir, other) = (crate::shared::test_dir("tls-recalled"), crate::shared::test_dir("tls-impostor"));
    let listener = Listener::open(settings(&dir, ""), &[]).await.unwrap();
    let impostor = Listener::open(settings(&other, ""), &[]).await.unwrap();
    let certificate = read(&dir, "server-cert.pem");
    let pin = pin_of(&certificate);
    pin.learn(&codenomad_tls_pin::key_of(&leaf(&read(&other, "server-cert.pem")).unwrap()).unwrap());
    assert!(shown(&listener, &pin, false).await.is_some());
    assert_eq!(pin.key(), codenomad_tls_pin::key_of(&leaf(&certificate).unwrap()));
    assert_eq!(shown(&impostor, &pin, false).await, None);
    let _ = (fs::remove_dir_all(dir), fs::remove_dir_all(other));
}

#[tokio::test]
async fn unusable_keys_are_replaced_and_a_read_error_is_not() {
    let dir = crate::shared::test_dir("tls-unusable");
    material(&settings(&dir, "")).unwrap();
    for content in [&b"truncated"[..], &[0xff]] {
        for name in ["ca-key.pem", "server-key.pem"] {
            fs::write(dir.join(name), content).unwrap();
        }
        Listener::open(settings(&dir, ""), &[]).await.unwrap();
        for name in ["ca-key.pem", "server-key.pem"] {
            assert!(KeyPair::from_pem(&read(&dir, name)).is_ok());
        }
    }
    // A directory in its place: a read error other than an absent file.
    fs::remove_file(dir.join("server-key.pem")).unwrap();
    fs::create_dir(dir.join("server-key.pem")).unwrap();
    assert!(material(&settings(&dir, "")).is_err());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_certificate_that_cannot_be_read_stops_the_start() {
    let dir = crate::shared::test_dir("tls-read-error");
    material(&settings(&dir, "")).unwrap();
    // A directory in its place: a read error other than an absent file.
    let first = dir.join("server-cert-first.pem");
    fs::create_dir(&first).unwrap();
    assert!(material(&settings(&dir, "")).is_err());
    fs::remove_dir(&first).unwrap();
    // Unreadable content is replaced.
    fs::write(dir.join("server-cert.pem"), [0xff_u8]).unwrap();
    material(&settings(&dir, "")).unwrap();
    assert!(fresh(&read(&dir, "server-cert.pem"), LEAF_DAYS - 1, &[]));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn keys_restored_from_elsewhere_do_not_stop_the_server() {
    let (dir, other) = (crate::shared::test_dir("tls-restored"), crate::shared::test_dir("tls-elsewhere"));
    material(&settings(&other, "")).unwrap();
    material(&settings(&dir, "")).unwrap();
    sign_leaf(&dir, 2);
    material(&settings(&dir, "")).unwrap();

    // Another authority key beside a good leaf: nothing is written, as a read-only folder needs.
    fs::copy(other.join("ca-key.pem"), dir.join("ca-key.pem")).unwrap();
    let (ca, certificate) = (read(&dir, "ca-cert.pem"), read(&dir, "server-cert.pem"));
    material(&settings(&dir, "")).unwrap();
    assert_eq!((read(&dir, "ca-cert.pem"), read(&dir, "server-cert.pem")), (ca, certificate));

    // Another server key: the first leaf of the former one is ignored.
    fs::copy(other.join("server-key.pem"), dir.join("server-key.pem")).unwrap();
    let started = material(&settings(&dir, "")).unwrap();
    assert_eq!(started.paired, Some(started.chain));
    let ca_key = KeyPair::from_pem(&read(&dir, "ca-key.pem")).unwrap();
    assert_eq!(key_in(&read(&dir, "ca-cert.pem")), Some(key_id(&ca_key)));
    let _ = (fs::remove_dir_all(dir), fs::remove_dir_all(other));
}

#[test]
fn a_leaf_still_good_is_left_alone() {
    let dir = crate::shared::test_dir("tls-good-leaf");
    material(&settings(&dir, "")).unwrap();
    let short = sign_leaf(&dir, 20);
    let again = material(&settings(&dir, "")).unwrap();
    assert_eq!(read(&dir, "server-cert.pem"), short);
    assert_eq!(again.paired.as_ref(), Some(&again.chain));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn an_expired_authority_keeps_its_key_and_name() {
    let dir = crate::shared::test_dir("tls-authority");
    material(&settings(&dir, "")).unwrap();
    let (kept, certificate) = (keys(&dir), read(&dir, "server-cert.pem"));
    let ca_key = KeyPair::from_pem(&kept.0).unwrap();
    let mut old = params(vec![], AUTHORITY_NAME, 1).unwrap();
    old.distinguished_name.push(DnType::CommonName, DnValue::PrintableString(AUTHORITY_NAME.try_into().unwrap()));
    old.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    old.not_before -= time::Duration::days(400);
    old.not_after -= time::Duration::days(2);
    let old = old.self_signed(&ca_key).unwrap().pem();
    fs::write(dir.join("ca-cert.pem"), &old).unwrap();

    let again = material(&settings(&dir, "")).unwrap();
    let renewed = read(&dir, "ca-cert.pem");
    assert_eq!(keys(&dir), kept);
    assert_eq!(leaf(&again.paired.unwrap()).unwrap(), leaf(&certificate).unwrap());
    assert!(fresh(&renewed, AUTHORITY_DAYS - 1, &[]));
    let subject =
        |pem: &str| x509_parser::parse_x509_certificate(&leaf(pem).unwrap()).unwrap().1.subject().as_raw().to_vec();
    assert_eq!(subject(&renewed), subject(&old));
    assert_eq!(key_in(&renewed), Some(key_id(&ca_key)));
    let _ = fs::remove_dir_all(dir);
}
