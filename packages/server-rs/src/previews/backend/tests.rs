use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::http::{HeaderMap, StatusCode as Status, header};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Client, Url};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{
    EXPECTED_SERVER, Generation, IDENTITY_CHALLENGE, Lane, PROOF,
    credentials::{Destination, credentials_path, normalize, saved_origin},
    identity_answer, proof, routes, sound_proof, ssh,
};
use crate::settings::Kind;

#[tokio::test]
async fn ssh_connect_browse_and_forget_own_one_exact_forward() {
    let directory = crate::shared::test_dir("ssh-relay");
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        directory.join("config.yaml").to_str().unwrap(),
    ));
    assert!(settings.patch(Kind::Config, "ui", &json!({"settings":{"multiBackend":true}})).is_ok());
    let server = json!({"id":"build","baseUrl":"http://far.example:9987","ssh":{"host":"fixture"}});
    assert!(settings.patch(Kind::State, "ui", &json!({"remoteServers":[server]})).is_ok());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (tx, _) = tokio::sync::mpsc::channel(1);
    let app = Arc::new(crate::App::new(
        crate::auth::Auth::new(crate::auth::Settings {
            username: "test".into(),
            password: None,
            file: None,
            cookie: "cn".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap(),
        address.port(),
        directory.clone(),
        directory.clone(),
        false,
        settings,
        json!({"serverId":"host-fixture"}),
        crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
        std::path::PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    let dest = saved_origin(&app, "build").unwrap();
    let forward = Arc::new(ssh::tests::fake(dest.origin.clone(), "ready"));
    app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest.clone(), forward.clone()));
    let router = routes()
        .merge(crate::auth::routes())
        .layer(axum::middleware::from_fn_with_state(app.clone(), crate::auth::admit))
        .with_state(app.clone());
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let base = format!("http://{address}");
    let client = Client::builder().no_proxy().build().unwrap();
    let host = format!("{base}/api/remote-servers/build");
    let identity = client.get(format!("{base}/api/auth/status"));
    let challenge = "x".repeat(43);
    let confirmed = identity.try_clone().unwrap().header(IDENTITY_CHALLENGE, &challenge).send().await.unwrap();
    assert_eq!(confirmed.headers()[IDENTITY_CHALLENGE], identity_answer(&challenge, "host-fixture"));
    assert_eq!(identity.header(EXPECTED_SERVER, "other-fixture").send().await.unwrap().status(), Status::NOT_FOUND);
    let connect = client.post(format!("{host}/connect")).header(header::ORIGIN, &base);
    let wrong = json!({"expected":{"baseUrl":"http://another.example","skipTlsVerify":false,"ssh":{"host":"fixture"}}});
    assert_eq!(connect.try_clone().unwrap().json(&wrong).send().await.unwrap().status(), Status::NOT_FOUND);
    let expected =
        json!({"expected":{"baseUrl":"http://far.example:9987","skipTlsVerify":false,"ssh":{"host":"fixture"}}});
    let mut wrong_identity = expected.clone();
    wrong_identity["expectedServerId"] = json!("another-installation");
    wrong_identity["username"] = json!("fixture");
    wrong_identity["password"] = json!("synthetic-only");
    let stale = connect.try_clone().unwrap().json(&wrong_identity).send().await.unwrap();
    assert_eq!(stale.status(), Status::NOT_FOUND);
    assert_eq!(stale.json::<Value>().await.unwrap()["error"], "unknown_server");
    let forward = Arc::new(ssh::tests::fake(dest.origin.clone(), "ready"));
    app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest.clone(), forward.clone()));
    let connected = connect.try_clone().unwrap().json(&expected).send().await.unwrap();
    assert_eq!(connected.status(), Status::OK);
    let proof = connected.headers()[PROOF].clone();
    let browse =
        client.post(format!("{host}/browse")).header(header::ORIGIN, &base).json(&json!({})).send().await.unwrap();
    assert_eq!(browse.status(), Status::OK);
    assert_eq!(browse.json::<Value>().await.unwrap()["listing"]["absolute"], "/");
    let relay = format!("{base}/api/backends/build/api");
    let metadata = client
        .get(format!("{relay}/meta"))
        .header(header::ORIGIN, &base)
        .header(PROOF, "bootstrap")
        .send()
        .await
        .unwrap();
    assert_eq!(metadata.status(), Status::OK);
    assert_eq!(metadata.headers()[PROOF], proof);
    let workspace = client.get(format!("{relay}/workspaces")).header(PROOF, proof.clone());
    assert_eq!(workspace.try_clone().unwrap().send().await.unwrap().status(), Status::OK);
    for route in ["git-stage/literal", "git-unstage/literal", "git-discard/confirmed"] {
        let response = client
            .post(format!("{relay}/workspaces/fixture/worktrees/root/{route}"))
            .header(PROOF, proof.clone())
            .header(header::ORIGIN, &base)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), Status::OK, "saved-server relay forwards {route}");
        assert_eq!(response.text().await.unwrap(), "saved-host");
    }
    let bound = client
        .get(format!("{base}/api/backends/build/workspaces/fixture/instance/api/session/ses_1"))
        .header(PROOF, proof.clone())
        .header("x-codenomad-session-placement", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(bound.status(), Status::OK);
    assert_eq!(bound.headers()["x-codenomad-history-placement"], "fixture");
    assert_eq!(bound.json::<Value>().await.unwrap()["data"]["id"], "ses_1");
    // A Rune window holds a saved server's session and names its own channel through the relay.
    let hold = client
        .get(format!("{relay}/native-browser/holds/{}/channel", uuid::Uuid::new_v4()))
        .header(PROOF, proof.clone())
        .header("x-codenomad-preview-channel", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(hold.text().await.unwrap(), "held");
    let refused_admin = client.get(format!("{relay}/opencode/logs")).header(PROOF, proof.clone()).send().await.unwrap();
    assert_eq!(refused_admin.status(), Status::NOT_FOUND);
    forward.until.cancel();
    forward.closed().await;
    let renewed = Arc::new(ssh::tests::fake(dest.origin.clone(), "ready"));
    app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest.clone(), renewed.clone()));
    assert_eq!(workspace.try_clone().unwrap().send().await.unwrap().status(), Status::OK);
    assert_eq!(
        app.previews.owners.exact(&app, "build", proof.to_str().unwrap()).unwrap().proof,
        proof.to_str().unwrap()
    );
    renewed.until.cancel();
    renewed.closed().await;
    let replacement = Arc::new(ssh::tests::fake(dest.origin.clone(), "replacement"));
    app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest.clone(), replacement.clone()));
    let response = workspace.try_clone().unwrap().send().await.unwrap();
    assert!(!response.status().is_success());
    replacement.closed().await;
    assert!(app.previews.owners.exact(&app, "build", proof.to_str().unwrap()).is_none());
    let forward = Arc::new(ssh::tests::fake(dest.origin.clone(), "ready"));
    app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest, forward.clone()));
    let connected = connect.json(&expected).send().await.unwrap();
    assert_eq!(connected.status(), Status::OK);
    let forgotten = client.get(format!("{relay}/workspaces")).header(PROOF, connected.headers()[PROOF].clone());
    assert_eq!(
        client.post(format!("{host}/forget")).header(header::ORIGIN, &base).send().await.unwrap().status(),
        Status::OK
    );
    tokio::time::timeout(Duration::from_secs(8), forward.closed()).await.unwrap();
    assert_eq!(forgotten.send().await.unwrap().status(), Status::NOT_FOUND);
    let dest = saved_origin(&app, "build").unwrap();
    let legacy = Arc::new(ssh::tests::fake(dest.origin.clone(), "legacy"));
    legacy.attach(reqwest::Client::builder()).await.unwrap();
    let key = URL_SAFE_NO_PAD.encode(legacy.host_key().unwrap());
    let bound_secret = json!({"servers":{"build":{
        "origin":dest.scope(), "serverId":"fake-ssh", "sshKey":key, "legacyIdentity":true,
    "secret":{"kind":"password","username":"fixture","password":"old-synthetic","cookie":"codenomad_session=synthetic-fixture"}
    }}});
    let mut unbound_secret = bound_secret.clone();
    unbound_secret["servers"]["build"].as_object_mut().unwrap().remove("serverId");
    std::fs::write(credentials_path(&app), unbound_secret.to_string()).unwrap();
    let mut recovering = expected.clone();
    recovering["expectedServerId"] = json!("fake-ssh");
    let connect = client.post(format!("{host}/connect")).header(header::ORIGIN, &base);
    assert_eq!(connect.try_clone().unwrap().json(&recovering).send().await.unwrap().status(), Status::NOT_FOUND);
    assert_eq!(connect.try_clone().unwrap().json(&json!({})).send().await.unwrap().status(), Status::CONFLICT);
    app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest.clone(), legacy.clone()));
    let mut explicit = expected.clone();
    explicit["username"] = json!("fixture");
    explicit["password"] = json!("synthetic-only");
    assert_eq!(connect.try_clone().unwrap().json(&explicit).send().await.unwrap().status(), Status::CONFLICT);
    legacy.closed().await;
    std::fs::write(credentials_path(&app), bound_secret.to_string()).unwrap();
    let legacy = Arc::new(ssh::tests::fake(dest.origin.clone(), "legacy"));
    app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest, legacy.clone()));
    recovering["username"] = json!("fixture");
    recovering["password"] = json!("synthetic-only");
    let receipt = connect.json(&recovering).send().await.unwrap();
    assert_eq!(receipt.status(), Status::OK);
    let response =
        client.get(format!("{relay}/workspaces")).header(PROOF, &receipt.headers()[PROOF]).send().await.unwrap();
    assert_eq!(response.status(), Status::OK);
    assert!(app.previews.close().await);
    assert!(legacy.finished());
    task.abort();
    let _ = task.await;
    drop(app);
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn queued_operations_keep_their_revocable_destination_generation() {
    let lane = Lane::default();
    let a = Destination { origin: Url::parse("http://a.test/").unwrap(), skip: false, ssh: Some("a".into()) };
    let b = Destination { origin: Url::parse("http://b.test/").unwrap(), ..a.clone() };
    let first = lane.admit(&a).unwrap();
    let queued = lane.admit(&a).unwrap();
    lane.revoke(|target| target == &b);
    assert!(first.is_cancelled() && queued.is_cancelled());
    let fresh = lane.admit(&a).unwrap();
    let forgetting = lane.forget();
    assert!(fresh.is_cancelled() && lane.admit(&a).is_none());
    drop(forgetting);
    assert!(!lane.admit(&a).unwrap().is_cancelled());
}

#[test]
fn saved_origins_and_proofs_retain_their_exact_scope() {
    assert_eq!(normalize("HTTPS://127.0.0.1:3000/").unwrap().as_str(), "https://127.0.0.1:3000/");
    for input in [
        "https://localhost/.",
        "https://localhost?",
        "https://localhost#",
        "https://user@localhost",
        "https://localhost\\path",
        "https://*.localhost",
        "file:///C:/test",
    ] {
        assert!(normalize(input).is_none(), "{input}");
    }
    assert!(sound_proof(&"x".repeat(43)));
    assert!(!sound_proof("bootstrap"));
    let mut headers = HeaderMap::new();
    headers.append(PROOF, "bootstrap".parse().unwrap());
    headers.append(PROOF, "other".parse().unwrap());
    assert_eq!(proof(&headers), None);
}

#[test]
fn detach_cancels_existing_transfers_only() {
    let signal = CancellationToken::new();
    let g = Generation {
        id: "fixture".into(),
        origin: normalize("https://127.0.0.1:3000").unwrap(),
        skip_tls: false,
        proof: "x".repeat(43),
        server: "fixture".into(),
        identity: [0; 32],
        transfers: Mutex::new(signal.child_token()),
        signal,
        cookie: Mutex::new(None),
        ssh: None,
        forward: Mutex::new(None),
    };
    let first = g.preview_lifetime();
    g.detach();
    assert!(first.is_cancelled());
    let second = g.preview_lifetime();
    assert!(!second.is_cancelled());
    g.signal.cancel();
    assert!(second.is_cancelled());
}
