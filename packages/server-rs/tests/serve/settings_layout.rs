use std::sync::{Arc, Mutex};

use axum::{
    Json, Router,
    extract::Path as RoutePath,
    http::{Method, StatusCode},
    routing::get,
};
use serde_json::{Value, json};

use super::*;

#[tokio::test]
async fn first_sends_sync_the_migrated_profile_and_reject_a_later_legacy_document() {
    let root = scratch("settings-layout");
    let project = root.join("project");
    fs::create_dir_all(&project).unwrap();
    let directory = dunce::canonicalize(&project).unwrap();
    let location = move || json!({"directory":directory});
    let session_location = location.clone();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = calls.clone();
    let stub = Router::new()
        .route("/api/location", get(move || async move { Json(location()) }))
        .route(
            "/api/session/{id}",
            get(move |RoutePath(id): RoutePath<String>| {
                let session_location = session_location.clone();
                async move {
                    Json(json!({"data": {"id": id, "projectID": "global", "title": id,
                        "time": {"created": 1}, "location": session_location()}}))
                }
            }),
        )
        .route(
            "/api/session/{id}/{operation}",
            axum::routing::on(
                axum::routing::MethodFilter::PUT.or(axum::routing::MethodFilter::POST),
                move |method: Method,
                      RoutePath((id, operation)): RoutePath<(String, String)>,
                      Json(body): Json<Value>| {
                    let recorded = recorded.clone();
                    async move {
                        recorded.lock().unwrap().push((method, id, operation, body));
                        StatusCode::NO_CONTENT
                    }
                },
            ),
        );
    let (native_url, proof) = owned_mock(&root, stub).await;

    let config_dir = root.join("config");
    fs::create_dir_all(&config_dir).unwrap();
    let config = config_dir.join("config.yaml");
    let kubeconfig = root.with_extension("kubeconfig");
    let kubeconfig_value = serde_json::to_string(kubeconfig.to_str().unwrap()).unwrap();
    let legacy = format!(
        concat!(
            "preferences:\n  locale: fr\n  environmentVariables:\n    CN_MIGRATION_TEST: from-legacy\n",
            "    hOmE: ignored\n    PATH: ignored\n    XDG_CONFIG_HOME: ignored\n    GIT_CONFIG_GLOBAL: ignored\n",
            "    https_proxy: ignored\n    GH_TOKEN: ignored\n    CUSTOM_AUTH: ignored\n    KUBECONFIG: {}\n",
            "server:\n  secureEnvVars: [CUSTOM_AUTH]\n",
        ),
        kubeconfig_value,
    );
    fs::write(&config, &legacy).unwrap();
    // The positional test launch injects the recorder instead of making any calls to the native CLI.
    let identity = root.join("identity.json");
    let args = [root.to_str().unwrap(), identity.to_str().unwrap(), "0", "fixture"];
    let mut server = Server::start_with(root.clone(), Path::new(env!("CARGO_BIN_EXE_codenomad-rs")), &args, |cmd| {
        cmd.env("CNRS_FIXTURE_URL", native_url)
            .env("CNRS_FIXTURE_PROOF", proof)
            .env("CNRS_FIXTURE_PASSWORD", "fixture-daemon")
            .env("CNRS_SERVER_PASSWORD", "fixture-only")
            .env("CNRS_FIXTURE_STDIN_STOP", "1");
    });
    let url = server.line().await;
    assert!(url.starts_with("http://127.0.0.1:"));
    let client = client();
    let login = client
        .post(format!("{url}/api/auth/login"))
        .json(&json!({"username": "codenomad", "password": "fixture-only"}))
        .send()
        .await
        .unwrap();
    assert!(login.status().is_success());
    let cookie = login.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap();
    let workspace: Value = client
        .post(format!("{url}/api/workspaces"))
        .header("cookie", cookie)
        .json(&json!({"path": project}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let workspace = workspace["id"].as_str().unwrap();
    let send = |kind: &str, body: &Value| {
        client
            .post(format!("{url}/workspaces/{workspace}/instance/api/session/ses_{kind}/{kind}"))
            .header("cookie", cookie)
            .json(body)
            .send()
    };
    let sends = [
        ("prompt", json!({"text":"test"})),
        ("command", json!({"name":"fixture","text":"test"})),
        ("shell", json!({"command":"echo test"})),
    ];
    for (kind, body) in &sends {
        let response = send(kind, body).await.unwrap();
        let status = response.status();
        assert_eq!(status, StatusCode::NO_CONTENT, "{kind}: {}", response.text().await.unwrap());
    }
    let actual = std::mem::take(&mut *calls.lock().unwrap());
    assert_eq!(actual.len(), 2 * sends.len());
    for ((kind, body), pair) in sends.iter().zip(actual.chunks_exact(2)) {
        let id = format!("ses_{kind}");
        assert_eq!(pair[0].0, Method::PUT);
        assert_eq!(pair[0].1, id);
        assert_eq!(pair[0].2, "environment");
        let vars = pair[0].3["variables"].as_object().unwrap();
        assert_eq!(vars["CN_MIGRATION_TEST"], "from-legacy");
        assert!(!vars.contains_key("KUBECONFIG"));
        assert_eq!(vars["GIT_ALLOW_PROTOCOL"], "file");
        assert_eq!(vars["npm_config_offline"], "true");
        assert_eq!(vars["npm_config_registry"], "http://127.0.0.1:0/");
        assert_eq!(Path::new(vars["npm_config_cache"].as_str().unwrap()), root.join("npm-cache"));
        for key in ["HOME", "PATH", "XDG_CONFIG_HOME", "GIT_CONFIG_GLOBAL"] {
            assert!(vars[key].as_str().is_some_and(|value| !value.is_empty()), "{key}");
        }
        let leaked: Vec<_> = vars.iter().filter_map(|(key, value)| (value == "ignored").then_some(key)).collect();
        assert!(leaked.is_empty(), "fixture-protected overrides reached the daemon: {leaked:?}");
        assert_eq!(pair[1], (Method::POST, id, (*kind).to_owned(), body.clone()));
    }

    fs::write(&config, &legacy).unwrap();
    for (kind, body) in &sends {
        let rejected = send(kind, body).await.unwrap();
        assert_eq!(rejected.status(), StatusCode::BAD_GATEWAY);
        assert_eq!(rejected.headers()["x-codenomad-before-dispatch"], "1");
        assert_eq!(rejected.json::<Value>().await.unwrap()["error"], "session_environment_failed");
    }
    assert!(calls.lock().unwrap().is_empty());
    assert_eq!(fs::read_to_string(config).unwrap(), legacy);
    server.child.stdin.take().unwrap().write_all(b"shutdown\n").await.unwrap();
    assert!(timeout(Duration::from_secs(30), server.child.wait()).await.unwrap().unwrap().success());
    fs::remove_dir_all(root).unwrap();
}
