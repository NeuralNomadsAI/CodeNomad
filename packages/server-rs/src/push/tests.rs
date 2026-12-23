use super::*;
use crate::{
    App, Shared, auth,
    auth::{Principal, remote::DeviceAdmission, tls},
    opencode::Native,
};
use axum::{
    Router,
    body::Body,
    extract::Request,
    http::{Method, StatusCode as Status, header},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hyper::service::Service as _;
use ring::{
    aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    agreement::{self, ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey},
    hkdf::{HKDF_SHA256, KeyType, Salt},
    rand::{SecureRandom, SystemRandom},
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct Len(usize);
impl KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

struct SentPush {
    endpoint: String,
    authorization: String,
    body: Vec<u8>,
    topic: Option<String>,
}

pub(super) fn decrypt_push_for_test(
    body: &[u8],
    sub_priv: EphemeralPrivateKey,
    sub_pub: &[u8; 65],
    auth: &[u8; 16],
) -> Value {
    let salt = &body[0..16];
    let as_pub = &body[21..86];
    let mut ct = body[86..].to_vec();
    let (cek, nonce_bytes) =
        agreement::agree_ephemeral(sub_priv, &UnparsedPublicKey::new(&ECDH_P256, as_pub), |shared| {
            let prk_key = Salt::new(HKDF_SHA256, auth).extract(shared);
            let mut info = Vec::with_capacity(14 + 65 + 65);
            info.extend_from_slice(b"WebPush: info\0");
            info.extend_from_slice(sub_pub);
            info.extend_from_slice(as_pub);
            let mut ikm = [0u8; 32];
            prk_key.expand(&[&info], Len(32)).unwrap().fill(&mut ikm).unwrap();
            let prk = Salt::new(HKDF_SHA256, salt).extract(&ikm);
            let mut cek = [0u8; 16];
            let mut nonce = [0u8; 12];
            prk.expand(&[b"Content-Encoding: aes128gcm\0"], Len(16)).unwrap().fill(&mut cek).unwrap();
            prk.expand(&[b"Content-Encoding: nonce\0"], Len(12)).unwrap().fill(&mut nonce).unwrap();
            (cek, nonce)
        })
        .unwrap();
    let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &cek).unwrap());
    let plain = key.open_in_place(Nonce::assume_unique_for_key(nonce_bytes), Aad::empty(), &mut ct).unwrap();
    assert_eq!(plain.last(), Some(&0x02));
    serde_json::from_slice(&plain[..plain.len() - 1]).unwrap()
}

pub(super) fn gen_subscriber_keys() -> (EphemeralPrivateKey, [u8; 65], [u8; 16], String, String) {
    let rng = SystemRandom::new();
    let priv_key = EphemeralPrivateKey::generate(&ECDH_P256, &rng).unwrap();
    let pub_obj = priv_key.compute_public_key().unwrap();
    let mut pub_bytes = [0u8; 65];
    pub_bytes.copy_from_slice(pub_obj.as_ref());
    let mut auth = [0u8; 16];
    rng.fill(&mut auth).unwrap();
    (priv_key, pub_bytes, auth, URL_SAFE_NO_PAD.encode(pub_bytes), URL_SAFE_NO_PAD.encode(auth))
}

fn test_app(skip_auth: bool) -> Shared {
    test_app_at(skip_auth, "127.0.0.1:9".parse().unwrap())
}

/// `opencode` is where the server reads OpenCode.
pub(super) fn test_app_at(skip_auth: bool, opencode: std::net::SocketAddr) -> Shared {
    let root = crate::shared::test_dir("web-push");
    let auth = auth::Auth::new(auth::Settings {
        username: "pascal".into(),
        password: (!skip_auth).then(|| "test-password".into()),
        file: None,
        cookie: "fixture".into(),
        token: false,
        managed_local: false,
        skip: skip_auth,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        root.join("config.yaml").to_str().unwrap(),
    ));
    let native = Native::test_connection(opencode);
    Arc::new(App::new(
        auth,
        0,
        root.clone(),
        root,
        false,
        settings,
        Value::Null,
        native,
        Default::default(),
        None,
        crate::files::watch::Watches::new(tokio::sync::mpsc::channel(1).0),
    ))
}

fn remote_channel(origin: &str) -> tls::Channel {
    tls::Channel {
        origin: origin.into(),
        origins: Arc::from([origin.to_owned()]),
        ingress: true,
        socket: CancellationToken::new(),
        principal: Arc::new(std::sync::Mutex::new(None)),
    }
}

async fn call_push(
    app: &Shared,
    method: Method,
    path: &str,
    principal: Principal,
    device: Option<DeviceAdmission>,
    channel: Option<tls::Channel>,
    extra_headers: &[(&str, &str)],
    body: Option<Value>,
) -> (Status, Value) {
    let router = routes().with_state(app.clone());
    let mut builder = Request::builder().method(method).uri(path);
    for (k, v) in extra_headers {
        builder = builder.header(*k, *v);
    }
    let payload = if let Some(b) = body {
        builder = builder.header("content-type", "application/json");
        Body::from(b.to_string())
    } else {
        Body::empty()
    };
    let mut req = builder.body(payload).unwrap();
    req.extensions_mut().insert(principal);
    if let Some(d) = device {
        req.extensions_mut().insert(d);
    }
    if let Some(c) = channel {
        req.extensions_mut().insert(c);
    }
    let resp = hyper_util::service::TowerToHyperService::new(router).call(req).await.unwrap();
    let status = resp.status();
    assert_eq!(
        resp.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
        Some("no-store"),
        "all /api/push/* responses must set Cache-Control: no-store"
    );
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test]
async fn subscribe_encrypt_route_isolation_dedup_revocation_and_handled_suppression() {
    let app = test_app(false);
    let sent: Arc<Mutex<Vec<SentPush>>> = Arc::new(Mutex::new(Vec::new()));
    let sent_hook = sent.clone();
    app.push.set_test_sender(Some(Arc::new(move |endpoint, auth_hdr, body, topic| {
        sent_hook.lock().unwrap().push(SentPush {
            endpoint: endpoint.url.to_string(),
            authorization: auth_hdr.to_owned(),
            body,
            topic: topic.map(str::to_owned),
        });
        transport::PushSendOutcome::Delivered
    })));

    let origin = "https://remote.codenomad.example";
    let dev_a = Uuid::new_v4();
    let dev_b = Uuid::new_v4();
    let adm_a = Some(DeviceAdmission { id: dev_a, logout_epoch: 0 });
    let adm_b = Some(DeviceAdmission { id: dev_b, logout_epoch: 0 });
    let chan = Some(remote_channel(origin));
    let principal = Principal(CancellationToken::new());

    // 1. Status returns VAPID public key (subscribed=false initially).
    let (s_init, b_init) =
        call_push(&app, Method::GET, "/api/push/status", principal.clone(), adm_a, chan.clone(), &[], None).await;
    assert_eq!(s_init, Status::OK);
    assert_eq!(b_init["enabled"], true);
    assert_eq!(b_init["subscribed"], false);
    assert!(!b_init["vapidPublicKey"].as_str().unwrap().is_empty());

    // 2. Device A subscribes with real P-256 keys.
    let (sub_priv, sub_pub, sub_auth, p256dh_b64, auth_b64) = gen_subscriber_keys();
    let (s_sub, b_sub) = call_push(
        &app,
        Method::PUT,
        "/api/push/subscription",
        principal.clone(),
        adm_a,
        chan.clone(),
        &[],
        Some(json!({
            "subscription": {
                "endpoint": "https://fcm.googleapis.com/fcm/send/device-a-token",
                "keys": { "p256dh": p256dh_b64, "auth": auth_b64 }
            },
            "preferences": { "directMessages": true, "needsInput": true, "sessionDone": false }
        })),
    )
    .await;
    assert_eq!(s_sub, Status::OK);
    assert_eq!(b_sub["subscribed"], true);

    // 3. Alert dispatched -> encrypted, privacy-safe, deduplicated, and route token isolated.
    let target = store::RouteTarget {
        kind: store::PushAlertKind::DirectMessage,
        thread_id: Some("dth_abcdef0123456789".into()),
        workspace_id: None,
        session_id: Some("ses_1".into()),
        directory: None,
    };
    let topic = transport::topic_header("direct:dth_abcdef0123456789");
    routes::dispatch_alert(
        &app,
        store::PushAlertKind::DirectMessage,
        "direct:dth_abcdef0123456789:dmsg_1",
        &topic,
        &target,
        |_| true,
    );
    // Duplicate trigger for exact same event key must be deduplicated.
    routes::dispatch_alert(
        &app,
        store::PushAlertKind::DirectMessage,
        "direct:dth_abcdef0123456789:dmsg_1",
        &topic,
        &target,
        |_| true,
    );
    tokio::time::sleep(Duration::from_millis(80)).await;

    let captured = sent.lock().unwrap().drain(..).collect::<Vec<_>>();
    assert_eq!(captured.len(), 1, "deduplication must send exactly one push for the event");
    assert_eq!(captured[0].endpoint, "https://fcm.googleapis.com/fcm/send/device-a-token");
    assert!(captured[0].authorization.starts_with("vapid t="));
    assert!(captured[0].topic.is_some());

    let alert = decrypt_push_for_test(&captured[0].body, sub_priv, &sub_pub, &sub_auth);
    assert_eq!(alert["v"], 1);
    assert_eq!(alert["kind"], "direct_message");
    let raw_alert = alert.to_string();
    assert!(!raw_alert.contains("dth_abcdef0123456789"), "push payload must hide threadId behind opaque routeToken");
    assert!(!raw_alert.contains("ses_1"), "push payload must hide sessionId behind opaque routeToken");
    let token = alert["routeToken"].as_str().unwrap().to_owned();

    // 4. Route token resolves ONLY for Device A; Device B receives 404.
    let (s_ra, b_ra) = call_push(
        &app,
        Method::GET,
        &format!("/api/push/routes/{token}"),
        principal.clone(),
        adm_a,
        chan.clone(),
        &[],
        None,
    )
    .await;
    assert_eq!(s_ra, Status::OK);
    assert_eq!(b_ra["kind"], "direct_message");
    assert_eq!(b_ra["threadId"], "dth_abcdef0123456789");
    assert_eq!(b_ra["sessionId"], "ses_1");

    let (s_rb, _) = call_push(
        &app,
        Method::GET,
        &format!("/api/push/routes/{token}"),
        principal.clone(),
        adm_b,
        chan.clone(),
        &[],
        None,
    )
    .await;
    assert_eq!(s_rb, Status::NOT_FOUND, "another device must never resolve Device A's route token");

    // 5. Already-handled suppression: when still_needed returns false, zero push fires.
    routes::dispatch_alert(
        &app,
        store::PushAlertKind::DirectMessage,
        "direct:dth_abcdef0123456789:dmsg_2",
        &topic,
        &target,
        |_| false,
    );
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(sent.lock().unwrap().is_empty(), "already-handled thread must suppress push");

    // 6. Paired-browser logout revokes Web Push subscriptions/route tokens and fences stale logout_epoch.
    let logout_router =
        Router::new().route("/api/auth/logout", axum::routing::post(auth::logout)).with_state(app.clone());
    let mut logout_req = Request::builder().method(Method::POST).uri("/api/auth/logout").body(Body::empty()).unwrap();
    logout_req.extensions_mut().insert(chan.clone().unwrap());
    logout_req.extensions_mut().insert(auth::remote::BrowserDevice(dev_a));
    let logout_resp = hyper_util::service::TowerToHyperService::new(logout_router).call(logout_req).await.unwrap();
    assert_eq!(logout_resp.status(), Status::OK);

    // Stale admission (logout_epoch: 0) is rejected with 401 on status, route resolution, and subscription writes.
    let (s_stale_route, _) = call_push(
        &app,
        Method::GET,
        &format!("/api/push/routes/{token}"),
        principal.clone(),
        adm_a,
        chan.clone(),
        &[],
        None,
    )
    .await;
    assert_eq!(s_stale_route, Status::UNAUTHORIZED, "stale logout_epoch must fail route lookup");
    let (s_stale_put, _) = call_push(
        &app,
        Method::PUT,
        "/api/push/subscription",
        principal.clone(),
        adm_a,
        chan.clone(),
        &[],
        Some(json!({
            "subscription": {
                "endpoint": "https://fcm.googleapis.com/fcm/send/recreate-after-logout",
                "keys": { "p256dh": p256dh_b64, "auth": auth_b64 }
            },
            "preferences": { "directMessages": true, "needsInput": true, "sessionDone": false }
        })),
    )
    .await;
    assert_eq!(s_stale_put, Status::UNAUTHORIZED, "stale logout_epoch must fail subscription upsert");

    // Even with the post-logout epoch, Device A's subscription and route token are gone.
    let post_logout_adm = Some(DeviceAdmission { id: dev_a, logout_epoch: app.previews.logout_epoch(dev_a) });
    let (s_after_logout, _) = call_push(
        &app,
        Method::GET,
        &format!("/api/push/routes/{token}"),
        principal.clone(),
        post_logout_adm,
        chan.clone(),
        &[],
        None,
    )
    .await;
    assert_eq!(s_after_logout, Status::NOT_FOUND, "logged-out device route tokens must be invalidated immediately");
    let (s_stat_revoked, b_stat_revoked) =
        call_push(&app, Method::GET, "/api/push/status", principal.clone(), post_logout_adm, chan.clone(), &[], None)
            .await;
    assert_eq!(s_stat_revoked, Status::OK);
    assert_eq!(b_stat_revoked["subscribed"], false);

    // 7. Local password revocation clears local subscriptions without affecting paired devices.
    let (_, _, _, p256dh_local, auth_local) = gen_subscriber_keys();
    let (s_local_sub, _) = call_push(
        &app,
        Method::PUT,
        "/api/push/subscription",
        principal.clone(),
        None,
        None,
        &[("origin", "http://localhost:9898")],
        Some(json!({
            "subscription": {
                "endpoint": "https://fcm.googleapis.com/fcm/send/local-browser-token",
                "keys": { "p256dh": p256dh_local, "auth": auth_local }
            },
            "preferences": { "directMessages": true, "needsInput": true, "sessionDone": false }
        })),
    )
    .await;
    assert_eq!(s_local_sub, Status::OK);
    let (_, _, _, p256dh_b, auth_b) = gen_subscriber_keys();
    let (s_dev_b_sub, _) = call_push(
        &app,
        Method::PUT,
        "/api/push/subscription",
        principal.clone(),
        adm_b,
        chan.clone(),
        &[],
        Some(json!({
            "subscription": {
                "endpoint": "https://fcm.googleapis.com/fcm/send/device-b-keep",
                "keys": { "p256dh": p256dh_b, "auth": auth_b }
            },
            "preferences": { "directMessages": true, "needsInput": true, "sessionDone": false }
        })),
    )
    .await;
    assert_eq!(s_dev_b_sub, Status::OK);
    app.push.revoke_local();
    let (_, b_local_after) = call_push(
        &app,
        Method::GET,
        "/api/push/status",
        principal.clone(),
        None,
        None,
        &[("origin", "http://localhost:9898")],
        None,
    )
    .await;
    assert_eq!(b_local_after["subscribed"], false, "revoke_local must clear local subscription");
    let (_, b_dev_b_after) = call_push(&app, Method::GET, "/api/push/status", principal, adm_b, chan, &[], None).await;
    assert_eq!(b_dev_b_after["subscribed"], true, "revoke_local must keep paired-device subscriptions");
}

#[tokio::test]
async fn gone_410_prunes_subscription_and_security_gates_enforce_auth_and_preview_blocks() {
    let app = test_app(false);
    app.push.set_test_sender(Some(Arc::new(|_, _, _, _| transport::PushSendOutcome::Gone)));

    let origin = "https://remote.codenomad.example";
    let dev = Uuid::new_v4();
    let adm = Some(DeviceAdmission { id: dev, logout_epoch: 0 });
    let chan = Some(remote_channel(origin));
    let principal = Principal(CancellationToken::new());
    let (_, _, _, p256dh_b64, auth_b64) = gen_subscriber_keys();

    let (s_sub, _) = call_push(
        &app,
        Method::PUT,
        "/api/push/subscription",
        principal.clone(),
        adm,
        chan.clone(),
        &[],
        Some(json!({
            "subscription": {
                "endpoint": "https://fcm.googleapis.com/fcm/send/expired-token",
                "keys": { "p256dh": p256dh_b64, "auth": auth_b64 }
            },
            "preferences": { "directMessages": true, "needsInput": true, "sessionDone": false }
        })),
    )
    .await;
    assert_eq!(s_sub, Status::OK);

    let target = store::RouteTarget {
        kind: store::PushAlertKind::DirectMessage,
        thread_id: Some("dth_gone1234567890".into()),
        workspace_id: None,
        session_id: Some("ses_gone".into()),
        directory: None,
    };
    routes::dispatch_alert(&app, store::PushAlertKind::DirectMessage, "direct:gone:1", "tag_gone", &target, |_| true);
    tokio::time::sleep(Duration::from_millis(80)).await;

    let (s_after, b_after) =
        call_push(&app, Method::GET, "/api/push/status", principal.clone(), adm, chan.clone(), &[], None).await;
    assert_eq!(s_after, Status::OK);
    assert_eq!(b_after["subscribed"], false, "410 Gone must automatically prune dead subscription");

    // Server-to-server request header is refused with 404 + no-store.
    let (s_srv, _) = call_push(
        &app,
        Method::GET,
        "/api/push/status",
        principal.clone(),
        adm,
        chan,
        &[("x-codenomad-server-request", "1")],
        None,
    )
    .await;
    assert_eq!(s_srv, Status::NOT_FOUND);

    // auth.skip refuses local push with 403 + no-store.
    let skip_app = test_app(true);
    let (s_skip, _) = call_push(
        &skip_app,
        Method::GET,
        "/api/push/status",
        principal.clone(),
        None,
        None,
        &[("origin", "http://localhost:9898")],
        None,
    )
    .await;
    assert_eq!(s_skip, Status::FORBIDDEN);

    // Local GET with Host: localhost:{port} succeeds without Origin/Referer; PUT requires explicit Origin.
    let (s_local_get, b_local_get) = call_push(
        &app,
        Method::GET,
        "/api/push/status",
        principal.clone(),
        None,
        None,
        &[("host", &format!("localhost:{}", app.port))],
        None,
    )
    .await;
    assert_eq!(s_local_get, Status::OK);
    assert_eq!(b_local_get["enabled"], true);
    let (s_local_put_no_origin, _) = call_push(
        &app,
        Method::PUT,
        "/api/push/subscription",
        principal,
        None,
        None,
        &[("host", &format!("localhost:{}", app.port))],
        Some(json!({})),
    )
    .await;
    assert_eq!(s_local_put_no_origin, Status::FORBIDDEN);

    // Preview-capability host blocks literal and percent-encoded /api/push/* with 404 + no-store.
    let preview_router = Router::new()
        .fallback(|| async { (Status::OK, "unexpected") })
        .layer(axum::middleware::from_fn_with_state(app.clone(), crate::previews::admit_local));
    for raw_path in ["/api/push/status", "/%61pi/push/status", "/api/%70ush/subscription;v=1"] {
        let req = Request::builder()
            .method(Method::GET)
            .uri(raw_path)
            .header(header::HOST, format!("{}.preview.localhost:{}", Uuid::new_v4(), app.port))
            .body(Body::empty())
            .unwrap();
        let resp = hyper_util::service::TowerToHyperService::new(preview_router.clone()).call(req).await.unwrap();
        assert_eq!(resp.status(), Status::NOT_FOUND, "preview host must refuse {raw_path}");
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-store"),
            "preview host refusal for {raw_path} must set Cache-Control: no-store"
        );
    }
}
