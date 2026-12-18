use std::sync::{Arc, Mutex};

use axum::{
    Extension, Json, Router,
    body::Body,
    extract::{Request, State},
    http::{Method, StatusCode as Status, header},
    middleware::from_fn_with_state,
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    auth::{devices, remote, tls},
    settings::profile,
    speech,
};

use super::{Harness, test_client};

#[tokio::test]
async fn remote_control_admits_speech_routes_and_blocks_local_only_and_removed_routes() {
    let upstream_router = Router::new().fallback(any(|req: Request| async move {
        match req.uri().path() {
            "/v1/audio/transcriptions" => Json(json!({"text": "remote transcript", "duration": 0.5})).into_response(),
            "/v1/audio/speech" => Response::builder()
                .status(Status::OK)
                .header(header::CONTENT_TYPE, "audio/mpeg")
                .body(Body::from(vec![1u8, 2u8, 3u8]))
                .unwrap(),
            _ => Status::NOT_FOUND.into_response(),
        }
    }));
    let up_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_addr = up_listener.local_addr().unwrap();
    let up_task = tokio::spawn(async move { axum::serve(up_listener, upstream_router).await.unwrap() });

    let cfg = format!("server:\n  speech: {{apiKey: sk-remote-test, baseUrl: 'http://{up_addr}/v1', ttsModel: tts}}\n");
    let direct = Harness::new("speech-remote-direct", Some(&cfg), false);
    let ingress_h = Harness::new("speech-remote-ingress", Some(&cfg), true);
    for h in [&direct, &ingress_h] {
        let scope = profile::scope_for_test(&h.app.settings.location.config, "stable", None).unwrap();
        h.app.settings.set_desktop_voice_env_for_test(Some(scope.identity), "stable".into());
    }

    let origin = "https://10.0.0.5:9898";
    let host = "10.0.0.5:9898";
    let client = test_client();

    for (ingress, is_server) in [(false, false), (false, true), (true, false), (true, true)] {
        let h = if ingress { &ingress_h } else { &direct };
        let payload = if ingress {
            axum::body::Bytes::new()
        } else {
            axum::body::Bytes::from(format!(r#"{{"origin":"{origin}"}}"#))
        };
        let issued = devices::issue(State(h.app.clone()), payload).await;
        assert_eq!(issued.status(), Status::OK);
        let link: Value =
            serde_json::from_slice(&axum::body::to_bytes(issued.into_body(), 4096).await.unwrap()).unwrap();
        let code = link["url"].as_str().unwrap().strip_prefix(&format!("{origin}/remote-pair#")).unwrap().to_owned();

        let channel = tls::Channel {
            origin: origin.to_owned(),
            origins: Arc::from([origin.to_owned()]),
            ingress,
            socket: CancellationToken::new(),
            principal: Arc::new(Mutex::new(None)),
        };
        let router = crate::auth::remote_routes()
            .merge(speech::routes())
            .layer(from_fn_with_state((h.app.clone(), None), remote::admit))
            .layer(Extension(channel))
            .with_state(h.app.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let base = format!("http://{addr}");

        let cookie = if is_server {
            let paired = client
                .post(format!("{base}/api/remote-control/server-pair"))
                .header(header::HOST, host)
                .header("x-codenomad-server-pairing", "1")
                .header(header::CONTENT_TYPE, "application/json")
                .body(json!({"code": code, "hostName": "peer-host"}).to_string())
                .send()
                .await
                .unwrap();
            assert_eq!(paired.status(), Status::OK);
            let cred = paired.json::<Value>().await.unwrap()["credential"].as_str().unwrap().to_owned();
            format!("{}={cred}", devices::COOKIE)
        } else {
            let paired = client
                .post(format!("{base}/api/remote-control/pair"))
                .header(header::HOST, host)
                .header(header::ORIGIN, origin)
                .json(&json!({"code": code}))
                .send()
                .await
                .unwrap();
            assert_eq!(paired.status(), Status::OK);
            paired.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned()
        };

        let send = |method: Method, path: &str, body: Option<Value>| {
            let mut req = client
                .request(method, format!("{base}{path}"))
                .header(header::HOST, host)
                .header(header::COOKIE, &cookie);
            if is_server {
                req = req.header("x-codenomad-server-request", "1");
            } else {
                req = req.header(header::ORIGIN, origin);
            }
            if let Some(b) = body {
                req = req.json(&b);
            }
            req.send()
        };

        // Admitted routes: capabilities (desktopVoiceConversationEngine=false, no consent), transcribe, synthesize/stream.
        let caps_res = send(Method::GET, "/api/speech/capabilities", None).await.unwrap();
        assert_eq!(caps_res.status(), Status::OK);
        let caps: Value = caps_res.json().await.unwrap();
        assert_eq!(caps["desktopVoiceConversationEngine"], false);
        assert!(caps.get("desktopLiveVoiceConsent").is_none());

        let tr_res = send(
            Method::POST,
            "/api/speech/transcribe",
            Some(json!({"audioBase64": "YXVkaW8=", "mimeType": "audio/mp4"})),
        )
        .await
        .unwrap();
        assert_eq!(tr_res.status(), Status::OK);
        assert_eq!(tr_res.json::<Value>().await.unwrap()["text"], "remote transcript");

        let syn_res =
            send(Method::POST, "/api/speech/synthesize/stream", Some(json!({"text": "Hello"}))).await.unwrap();
        assert_eq!(syn_res.status(), Status::OK);
        assert_eq!(syn_res.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(syn_res.bytes().await.unwrap().as_ref(), &[1u8, 2u8, 3u8]);

        // Local-only and removed routes return 404 remotely.
        for (method, path, body) in [
            (Method::GET, "/api/speech/conversation/engine", None),
            (Method::PATCH, "/api/speech/conversation/engine", Some(json!({"engine": "gemini-live"}))),
            (Method::PUT, "/api/speech/conversation/consent", Some(json!({"engine": "gemini-live", "version": 2}))),
            (Method::POST, "/api/speech/synthesize", Some(json!({"text": "Hello"}))),
        ] {
            let res = send(method.clone(), path, body).await.unwrap();
            assert_eq!(res.status(), Status::NOT_FOUND, "remote ({ingress}, {is_server}) {method} {path}");
        }

        server.abort();
    }

    up_task.abort();
}
