use std::{sync::Arc, time::Duration};

use axum::http::{StatusCode as Status, header};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::Client;
use serde_json::{Value, json};

use super::super::{
    EXPECTED_SERVER, IDENTITY_CHALLENGE, PROOF,
    credentials::{credentials_path, saved_origin},
    identity_answer, routes, ssh,
};
use super::relay_app;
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
    let app = relay_app(directory.clone(), settings, address.port());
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
    {
        use axum::{
            Extension,
            body::{Body, to_bytes},
            http::Request,
        };
        use hyper::service::Service;
        use tokio_util::sync::CancellationToken;

        let origin = "https://browser.example.test";
        let channel = crate::auth::tls::Channel {
            origin: origin.to_owned(),
            origins: Arc::from(vec![origin.to_owned()]),
            ingress: false,
            socket: CancellationToken::new(),
            principal: Arc::new(std::sync::Mutex::new(None)),
        };
        let remote = hyper_util::service::TowerToHyperService::new(
            routes()
                .layer(Extension(crate::auth::remote::BrowserDevice(uuid::Uuid::new_v4())))
                .layer(Extension(crate::auth::Principal(CancellationToken::new())))
                .layer(Extension(channel))
                .with_state(app.clone()),
        );
        let get = |path| Request::builder().uri(path).header(PROOF, &proof).body(Body::empty()).unwrap();
        let owner = "/api/backends/build/api/storage/config/server";
        let entries =
            "/api/backends/build/workspaces/fixture/instance/api/experimental/session/ses_1/instructions/entries";
        for opted_in in [false, true] {
            let flag = opted_in.then_some(true);
            assert!(app.settings.patch(Kind::Config, "ui", &json!({"settings":{"multiBackend":flag}})).is_ok());
            let response = remote.call(get(owner)).await.unwrap();
            assert_eq!(response.status(), Status::OK);
            let value: Value = serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
            assert_eq!(value.get("memoryEnabled").and_then(Value::as_bool), flag);
            assert_eq!(value["logLevel"], "INFO");
            let response = remote.call(get(entries)).await.unwrap();
            assert_eq!(response.status(), Status::OK);
            let listing: Value = serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
            let rows = listing["data"].as_array().unwrap();
            assert_eq!(rows.len(), if opted_in { 2 } else { 1 });
            assert_eq!(rows.last().unwrap()["key"], "codenomad.voice-mode");
        }
    }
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
    let refused_admin =
        client.post(format!("{relay}/remote-control/start")).header(PROOF, proof.clone()).send().await.unwrap();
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
