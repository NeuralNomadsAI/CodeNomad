use super::*;
use reqwest::{Client, Method, RequestBuilder, Response};

#[path = "approval_tests/direct_link.rs"]
mod direct_link;

const ROOT: &str = "/api/remote-control/device-requests";
const CLAIM: &str = "/api/remote-control/device-requests/claim";
const CANCEL: &str = "/api/remote-control/device-requests/cancel";
const DECISION: &str = "/api/remote-control/device-requests/decision";

struct Fixture {
    app: Shared,
    client: Client,
    requester: Client,
    origin: String,
    base: String,
    first_link: String,
}

impl Fixture {
    async fn new(enabled: bool) -> Self {
        Self::with_origins(enabled, vec![]).await
    }

    async fn with_origins(enabled: bool, origins: Vec<String>) -> Self {
        Self::with_port(enabled, origins, 0).await
    }

    async fn with_port(enabled: bool, origins: Vec<String>, port: u16) -> Self {
        let dir = crate::shared::test_dir("rc-approval");
        let app = build_app(&dir, port, origins, false, enabled);
        app.remote_control.set_opener(Arc::new(|req| {
            Box::pin(async move {
                let (tunnel, _) = FakeTunnel::live(&req.route);
                (req.on_origin)(tunnel.url.clone());
                Ok(tunnel as Arc<dyn TunnelSession>)
            })
        }));
        let (status, started) = response_json(start_route(State(app.clone())).await).await;
        assert_eq!(status, Status::OK);
        let origin = started["status"]["remoteUrl"].as_str().unwrap().to_owned();
        let base = format!("http://127.0.0.1:{}", app.remote_control.ingress_port().unwrap());
        let first_link = started["pairing"]["url"].as_str().unwrap().to_owned();
        Self {
            app,
            origin,
            base,
            first_link,
            client: Client::builder().no_proxy().build().unwrap(),
            requester: Client::builder().no_proxy().build().unwrap(),
        }
    }

    fn at(&self, method: Method, path: &str) -> RequestBuilder {
        self.at_from(&self.client, method, path)
    }

    fn at_from(&self, client: &Client, method: Method, path: &str) -> RequestBuilder {
        client
            .request(method, format!("{}{path}", self.base))
            .header(header::HOST, self.origin.strip_prefix("https://").unwrap())
    }

    fn post(&self, path: &str) -> RequestBuilder {
        self.at(Method::POST, path).header(header::ORIGIN, &self.origin)
    }

    async fn pair(&self, link: &str) -> String {
        let code = link.split_once('#').unwrap().1;
        let response = self
            .post("/api/remote-control/pair")
            .header(header::USER_AGENT, "Linux Firefox/121")
            .json(&json!({"code":code}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), Status::OK);
        Self::cookie(&response)
    }

    fn cookie(response: &Response) -> String {
        response.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned()
    }

    async fn snapshot(&self, cookie: &str) -> Value {
        self.at(Method::GET, ROOT)
            .header(header::COOKIE, cookie)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn create(&self) -> Value {
        self.at_from(&self.requester, Method::POST, ROOT)
            .header(header::ORIGIN, &self.origin)
            .header(header::USER_AGENT, "Android Chrome/121")
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn claim(&self, proof: &Value) -> Response {
        self.at_from(&self.requester, Method::POST, CLAIM)
            .header(header::ORIGIN, &self.origin)
            .json(&json!({"proof":proof}))
            .send()
            .await
            .unwrap()
    }

    async fn pair_until_full(&self, current: usize) {
        for _ in current..32 {
            let (status, link) = response_json(auth::devices::issue(State(self.app.clone()), Bytes::new()).await).await;
            assert_eq!(status, Status::OK);
            self.pair(link["url"].as_str().unwrap()).await;
        }
    }

    async fn approve(&self, cookie: &str, ticket: &Value) -> Response {
        let pending = self.snapshot(cookie).await;
        self.post(DECISION)
            .header(header::COOKIE, cookie)
            .json(&json!({"action":"approve","id":pending["pending"]["id"],"code":ticket["code"]}))
            .send()
            .await
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.app.data);
    }
}

#[tokio::test]
async fn device_approval_saved_server_approves_and_redeems_only_on_the_server_pairing_channel() {
    let fx = Fixture::new(true).await;
    let devices = fx.app.devices.as_ref().unwrap();
    let invitation = auth::devices::invitations::create(devices, &fx.origin, "Family".into(), 7).await.unwrap();
    let server_pair = |code: &str| {
        fx.at(Method::POST, "/api/remote-control/server-pair")
            .header("x-codenomad-server-pairing", "1")
            .json(&json!({"code":code,"hostName":"Family relay"}))
    };
    let first = server_pair(invitation["url"].as_str().unwrap().split_once('#').unwrap().1)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(first["device"]["invitationName"], "Family");
    let cookie = |receipt: &Value| format!("{}={}", auth::devices::COOKIE, receipt["credential"].as_str().unwrap());
    let approver = cookie(&first);
    let paired = |method: Method, path: &str| {
        fx.at(method, path).header("x-codenomad-server-request", "1").header(header::COOKIE, &approver)
    };
    let meta = paired(Method::GET, "/api/meta")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert!(meta["capabilities"].as_array().unwrap().iter().any(|cap| cap == "device-approval"));

    let request = fx
        .at_from(&fx.requester, Method::POST, ROOT)
        .header(header::ORIGIN, &fx.origin)
        .header("x-codenomad-device-request", "saved-server")
        .header(header::USER_AGENT, "CodeNomad (Android)")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let proof = request["proof"].as_str().unwrap();
    assert_eq!(proof.len(), 32);
    assert_eq!(server_pair(proof).send().await.unwrap().status(), Status::UNAUTHORIZED);
    let snapshot =
        paired(Method::GET, ROOT).send().await.unwrap().error_for_status().unwrap().json::<Value>().await.unwrap();
    assert_eq!(snapshot["pending"]["device"], "Android · CodeNomad");
    let decide = json!({"action":"approve","id":snapshot["pending"]["id"],"code":request["code"]});
    assert_eq!(
        fx.post(DECISION).header(header::COOKIE, &approver).json(&decide).send().await.unwrap().status(),
        Status::NOT_FOUND,
        "a relay credential uses the server-device protocol"
    );
    assert_eq!(paired(Method::POST, DECISION).json(&decide).send().await.unwrap().status(), Status::NO_CONTENT);
    let claim = fx.claim(&request["proof"]).await;
    assert!(claim.headers().get(header::SET_COOKIE).is_none());
    assert_eq!(claim.json::<Value>().await.unwrap()["state"], "approvedForServer");
    let snapshot = paired(Method::GET, ROOT).send().await.unwrap().json::<Value>().await.unwrap();
    assert_eq!(snapshot["devices"].as_array().unwrap().len(), 1, "the relay has not redeemed the grant");
    assert_eq!(
        fx.post("/api/remote-control/pair").json(&json!({"code":proof})).send().await.unwrap().status(),
        Status::UNAUTHORIZED
    );
    let receipt = server_pair(proof).send().await.unwrap().error_for_status().unwrap().json::<Value>().await.unwrap();
    assert_eq!(receipt["device"]["approvedBy"], "CodeNomad · Family relay");
    let invites = auth::devices::invitations::list(devices).await.unwrap();
    assert_eq!(invites[0]["name"], "Family");
    assert_eq!(invites[0]["useCount"], 1);
    assert_eq!(server_pair(proof).send().await.unwrap().status(), Status::UNAUTHORIZED);
    assert_eq!(fx.claim(&request["proof"]).await.status(), Status::GONE);
    let new_device = Client::builder().no_proxy().build().unwrap();
    let auth = fx
        .at_from(&new_device, Method::GET, "/api/auth/status")
        .header(header::COOKIE, cookie(&receipt))
        .header("x-codenomad-server-request", "1")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(auth["authenticated"], true);
    assert_eq!(paired(Method::DELETE, ROOT).send().await.unwrap().status(), Status::NOT_FOUND);
    stop_route(State(fx.app.clone())).await;
}

#[tokio::test]
async fn device_approval_tunnel_lifecycle_keeps_secrets_with_the_requester() {
    let fx = Fixture::new(true).await;
    assert_eq!(fx.post(ROOT).send().await.unwrap().status(), Status::SERVICE_UNAVAILABLE, "first device needs a link");
    let paired = fx.pair(&fx.first_link).await;
    assert_eq!(fx.at(Method::POST, ROOT).send().await.unwrap().status(), Status::FORBIDDEN);
    let auth: Value = fx.at(Method::GET, "/api/auth/status").send().await.unwrap().json().await.unwrap();
    assert_eq!(auth["deviceApprovalAvailable"], true);
    let ticket = fx.create().await;
    let code = ticket["code"].as_str().unwrap();
    assert_eq!(code.len(), 6);
    assert_eq!(ticket["expiresIn"], 180);
    assert_eq!(fx.post(ROOT).send().await.unwrap().json::<Value>().await.unwrap()["code"], "approval_pending");
    let snapshot = fx.snapshot(&paired).await;
    let pending = &snapshot["pending"];
    let id = &pending["id"];
    assert_eq!(pending["device"], "Android · Chrome");
    assert!(pending["createdAt"].is_string());
    assert!(pending.get("code").is_none() && pending.get("proof").is_none());
    let claim = fx.claim(&ticket["proof"]).await;
    assert!(claim.headers().get(header::SET_COOKIE).is_none());
    assert_eq!(claim.json::<Value>().await.unwrap()["state"], "pending");
    assert_eq!(fx.claim(&json!("X".repeat(43))).await.status(), Status::GONE);
    let allow = json!({"action":"approve","id":id,"code":code});
    assert_eq!(fx.post(DECISION).json(&allow).send().await.unwrap().status(), Status::UNAUTHORIZED);
    let decide = |input: &Value| fx.post(DECISION).header(header::COOKIE, &paired).json(input);
    assert_eq!(
        decide(&json!({"action":"approve","id":id})).send().await.unwrap().status(),
        Status::UNPROCESSABLE_ENTITY
    );
    let wrong = if code == "AAAAAA" { "BBBBBB" } else { "AAAAAA" };
    assert_eq!(
        decide(&json!({"action":"approve","id":id,"code":wrong})).send().await.unwrap().status(),
        Status::UNPROCESSABLE_ENTITY
    );
    assert_eq!(decide(&allow).send().await.unwrap().status(), Status::NO_CONTENT);
    assert_eq!(decide(&allow).send().await.unwrap().status(), Status::GONE);
    assert_eq!(fx.snapshot(&paired).await["devices"].as_array().unwrap().len(), 1);
    let claim = fx.claim(&ticket["proof"]).await;
    let new_device = Fixture::cookie(&claim);
    assert_eq!(claim.headers()[header::CONNECTION], "close");
    assert_eq!(claim.json::<Value>().await.unwrap()["state"], "approved");
    assert_eq!(fx.claim(&ticket["proof"]).await.status(), Status::GONE);
    let auth: Value = fx
        .at_from(&fx.requester, Method::GET, "/api/auth/status")
        .header(header::COOKIE, &new_device)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(auth["authenticated"], true);
    let snapshot: Value = fx
        .at_from(&fx.requester, Method::GET, ROOT)
        .header(header::COOKIE, &new_device)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(snapshot["pending"].is_null());
    assert_eq!(snapshot["devices"].as_array().unwrap().len(), 2);
    assert_eq!(snapshot["devices"][1]["approvedBy"], "Linux · Firefox");
    let refused = fx.post(ROOT).send().await.unwrap();
    assert_eq!(refused.status(), Status::TOO_MANY_REQUESTS);
    assert!(refused.headers().contains_key(header::RETRY_AFTER));
    stop_route(State(fx.app.clone())).await;
}

#[tokio::test]
async fn device_approval_refusal_and_shared_failure_bucket() {
    let fx = Fixture::new(true).await;
    let paired = fx.pair(&fx.first_link).await;
    let ticket = fx.create().await;
    let snapshot = fx.snapshot(&paired).await;
    let id = &snapshot["pending"]["id"];
    for _ in 0..10 {
        let failure = fx
            .at(Method::POST, "/api/remote-control/server-pair")
            .header("x-codenomad-server-pairing", "1")
            .json(&json!({"code":"a".repeat(32),"hostName":"Fixture"}))
            .send()
            .await
            .unwrap();
        assert_eq!(failure.status(), Status::UNAUTHORIZED);
    }
    let response = fx
        .post(DECISION)
        .header(header::COOKIE, &paired)
        .json(&json!({"action":"approve","id":id,"code":"wrong!"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), Status::TOO_MANY_REQUESTS);
    let response = fx
        .post(DECISION)
        .header(header::COOKIE, &paired)
        .json(&json!({"action":"refuse","id":id}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), Status::NO_CONTENT);
    let claim = fx.claim(&ticket["proof"]).await;
    assert!(claim.headers().get(header::SET_COOKIE).is_none());
    assert_eq!(claim.json::<Value>().await.unwrap()["state"], "refused");
    assert_eq!(fx.snapshot(&paired).await["devices"].as_array().unwrap().len(), 1);
    stop_route(State(fx.app.clone())).await;
}

#[tokio::test]
async fn device_approval_checks_disk_capacity_without_evicting_any_device() {
    let fx = Fixture::new(true).await;
    let paired = fx.pair(&fx.first_link).await;
    let ticket = fx.create().await;
    fx.pair_until_full(1).await;
    let before = fx.snapshot(&paired).await;
    let id = &before["pending"]["id"];
    let response = fx
        .post(DECISION)
        .header(header::COOKIE, &paired)
        .json(&json!({"action":"approve","id":id,"code":ticket["code"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), Status::CONFLICT);
    assert_eq!(response.json::<Value>().await.unwrap()["code"], "approval_full");
    assert_eq!(fx.post(ROOT).send().await.unwrap().json::<Value>().await.unwrap()["code"], "approval_full");
    let after = fx.snapshot(&paired).await;
    let ids = |snap: Value| snap["devices"].as_array().unwrap().iter().map(|d| d["id"].clone()).collect::<Vec<_>>();
    assert_eq!(ids(before), ids(after));
    stop_route(State(fx.app.clone())).await;
}

#[tokio::test]
async fn device_approval_claim_checks_capacity_after_approval() {
    let fx = Fixture::new(true).await;
    let paired = fx.pair(&fx.first_link).await;
    let ticket = fx.create().await;
    assert_eq!(fx.approve(&paired, &ticket).await.status(), Status::NO_CONTENT);
    fx.pair_until_full(1).await;
    let before = fx.snapshot(&paired).await;
    let claim = fx.claim(&ticket["proof"]).await;
    assert_eq!(claim.status(), Status::CONFLICT);
    assert!(claim.headers().get(header::SET_COOKIE).is_none());
    assert_eq!(claim.json::<Value>().await.unwrap()["code"], "approval_full");
    let after = fx.snapshot(&paired).await;
    let ids = |snap: Value| snap["devices"].as_array().unwrap().iter().map(|d| d["id"].clone()).collect::<Vec<_>>();
    assert_eq!(ids(before), ids(after));
    let spare = fx.snapshot(&paired).await["devices"][1]["id"].as_str().unwrap().to_owned();
    assert_eq!(auth::devices::revoke(State(fx.app.clone()), RoutePath(spare)).await.status(), Status::NO_CONTENT);
    assert_eq!(fx.claim(&ticket["proof"]).await.json::<Value>().await.unwrap()["state"], "approved");
    assert_eq!(fx.claim(&ticket["proof"]).await.status(), Status::GONE);
    stop_route(State(fx.app.clone())).await;
}

#[tokio::test]
async fn device_approval_stop_leaves_no_unclaimed_device() {
    let fx = Fixture::new(true).await;
    let paired = fx.pair(&fx.first_link).await;
    let ticket = fx.create().await;
    assert_eq!(fx.approve(&paired, &ticket).await.status(), Status::NO_CONTENT);
    assert_eq!(fx.snapshot(&paired).await["devices"].as_array().unwrap().len(), 1);
    stop_route(State(fx.app.clone())).await;
    let disk: Value =
        serde_json::from_slice(&std::fs::read(fx.app.data.join("remote-control-devices.json")).unwrap()).unwrap();
    assert_eq!(disk["devices"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn device_approval_refusal_checks_revocation_by_another_backend() {
    let fx = Fixture::new(true).await;
    let paired = fx.pair(&fx.first_link).await;
    let ticket = fx.create().await;
    let snapshot = fx.snapshot(&paired).await;
    let actor = snapshot["devices"][0]["id"].as_str().unwrap().to_owned();
    let other = build_test_app(&fx.app.data, vec![], false);
    let revoked = auth::devices::revoke(State(other), RoutePath(actor)).await;
    assert_eq!(revoked.status(), Status::NO_CONTENT);
    // Transport authentication still has a warm last-seen entry in the first backend.
    let auth: Value = fx
        .at(Method::GET, "/api/auth/status")
        .header(header::COOKIE, &paired)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(auth["authenticated"], true);
    let read = fx.at(Method::GET, ROOT).header(header::COOKIE, &paired).send().await.unwrap();
    assert_eq!(read.status(), Status::UNAUTHORIZED);
    let response = fx
        .post(DECISION)
        .header(header::COOKIE, &paired)
        .json(&json!({"action":"refuse","id":snapshot["pending"]["id"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), Status::UNAUTHORIZED);
    assert_eq!(fx.claim(&ticket["proof"]).await.json::<Value>().await.unwrap()["state"], "pending");
    stop_route(State(fx.app.clone())).await;
}

#[tokio::test]
async fn device_approval_refuses_authority_lost_while_waiting_for_registry() {
    let fx = Fixture::new(true).await;
    let paired = fx.pair(&fx.first_link).await;
    let ticket = fx.create().await;
    let snapshot = fx.snapshot(&paired).await;
    let id = &snapshot["pending"]["id"];
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(fx.app.data.join("remote-control-devices.json.lock"))
        .unwrap();
    file.lock().unwrap();
    let decision = fx
        .post(DECISION)
        .header(header::COOKIE, &paired)
        .json(&json!({"action":"approve","id":id,"code":ticket["code"]}));
    let decision = tokio::spawn(decision.send());
    tokio::time::timeout(Duration::from_secs(3), async {
        while !auth::devices::approval::deciding_for_test(&fx.app) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let logout = fx.post("/api/auth/logout").header(header::COOKIE, &paired).send().await.unwrap();
    assert_eq!(logout.status(), Status::OK);
    drop(file);
    assert_eq!(decision.await.unwrap().unwrap().status(), Status::UNAUTHORIZED);
    assert_eq!(fx.claim(&ticket["proof"]).await.json::<Value>().await.unwrap()["state"], "pending");
    assert_eq!(fx.snapshot(&paired).await["devices"].as_array().unwrap().len(), 1);
    stop_route(State(fx.app.clone())).await;
}

#[tokio::test]
async fn device_approval_direct_https_isolated_from_other_origins_and_tunnel() {
    let origin = "https://one.example";
    let foreign = "https://two.example";
    let origins: Arc<[String]> = Arc::from(vec![origin.into(), foreign.into()]);
    let fx = Fixture::with_origins(true, origins.to_vec()).await;
    let tunnel_device = fx.pair(&fx.first_link).await;
    let direct = Router::new()
        .merge(auth::routes())
        .merge(auth::remote_routes())
        .layer(from_fn_with_state((fx.app.clone(), None), auth::remote::admit))
        .layer(axum::middleware::from_fn(move |mut req: axum::extract::Request, next: axum::middleware::Next| {
            let origins = origins.clone();
            async move {
                req.extensions_mut().insert(auth::tls::Channel {
                    origin: origins[0].clone(),
                    origins,
                    ingress: false,
                    socket: CancellationToken::new(),
                    principal: Default::default(),
                });
                next.run(req).await
            }
        }))
        .with_state(fx.app.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let listener_task = tokio::spawn(async move { axum::serve(listener, direct).await.unwrap() });
    let at = |method, path: &str, origin: &str| {
        fx.client
            .request(method, format!("{base}{path}"))
            .header(header::HOST, origin.trim_start_matches("https://"))
            .header(header::ORIGIN, origin)
    };
    let pair = async |origin: &str| {
        let (status, link) = response_json(
            auth::devices::issue(State(fx.app.clone()), Bytes::from(json!({"origin":origin}).to_string())).await,
        )
        .await;
        assert_eq!(status, Status::OK);
        let code = link["url"].as_str().unwrap().split_once('#').unwrap().1;
        Fixture::cookie(
            &at(Method::POST, "/api/remote-control/pair", origin)
                .json(&json!({"code":code}))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap(),
        )
    };
    let local = pair(origin).await;
    let other = pair(foreign).await;
    let public = at(Method::GET, "/api/auth/status", origin).send().await.unwrap().json::<Value>().await.unwrap();
    assert_eq!(public["deviceApprovalAvailable"], true);
    let ticket =
        at(Method::POST, ROOT, origin).send().await.unwrap().error_for_status().unwrap().json::<Value>().await.unwrap();
    let snapshot = |cookie: &str, origin| at(Method::GET, ROOT, origin).header(header::COOKIE, cookie);
    let mine = snapshot(&local, origin).send().await.unwrap().json::<Value>().await.unwrap();
    assert_eq!(mine["devices"].as_array().unwrap().len(), 1);
    let body = json!({"action":"approve","id":mine["pending"]["id"],"code":ticket["code"]});
    assert!(fx.snapshot(&tunnel_device).await["pending"].is_null());
    assert!(snapshot(&other, foreign).send().await.unwrap().json::<Value>().await.unwrap()["pending"].is_null());
    let decide = |cookie: &str, origin| at(Method::POST, DECISION, origin).header(header::COOKIE, cookie).json(&body);
    assert_eq!(decide(&other, foreign).send().await.unwrap().status(), Status::GONE);
    assert_eq!(
        fx.post(DECISION).header(header::COOKIE, &tunnel_device).json(&body).send().await.unwrap().status(),
        Status::GONE
    );
    assert_eq!(decide(&local, origin).send().await.unwrap().status(), Status::NO_CONTENT);
    let claim = |origin| at(Method::POST, CLAIM, origin).json(&json!({"proof":ticket["proof"]}));
    assert_eq!(claim(foreign).send().await.unwrap().status(), Status::GONE);
    assert_eq!(fx.claim(&ticket["proof"]).await.status(), Status::GONE);
    stop_route(State(fx.app.clone())).await;
    let paired = Fixture::cookie(&claim(origin).send().await.unwrap().error_for_status().unwrap());
    let inventory =
        snapshot(&paired, origin).send().await.unwrap().error_for_status().unwrap().json::<Value>().await.unwrap();
    assert_eq!(inventory["devices"].as_array().unwrap().len(), 2);
    assert_eq!(inventory["devices"][1]["origin"], origin);
    listener_task.abort();
}

#[tokio::test]
async fn device_approval_cancellation_requires_the_requesters_proof() {
    let fx = Fixture::new(true).await;
    let paired = fx.pair(&fx.first_link).await;
    let ticket = fx.create().await;
    let cancel = |proof: &Value| fx.post(CANCEL).json(&json!({"proof":proof}));
    assert_eq!(cancel(&ticket["code"]).send().await.unwrap().status(), Status::GONE);
    let pending = fx.snapshot(&paired).await;
    assert!(pending["pending"]["id"].is_string());
    assert_eq!(cancel(&ticket["proof"]).send().await.unwrap().status(), Status::NO_CONTENT);
    assert_eq!(fx.claim(&ticket["proof"]).await.status(), Status::GONE);
    assert!(fx.snapshot(&paired).await["pending"].is_null());
    let decision = fx
        .post(DECISION)
        .header(header::COOKIE, paired)
        .json(&json!({"action":"approve","id":pending["pending"]["id"],"code":ticket["code"]}));
    assert_eq!(decision.send().await.unwrap().status(), Status::GONE);
    stop_route(State(fx.app.clone())).await;
}

#[cfg(windows)]
#[tokio::test]
async fn device_approval_can_retry_a_failed_registry_replacement() {
    use std::os::windows::fs::OpenOptionsExt;
    let fx = Fixture::new(true).await;
    let paired = fx.pair(&fx.first_link).await;
    let ticket = fx.create().await;
    assert_eq!(fx.approve(&paired, &ticket).await.status(), Status::NO_CONTENT);
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(fx.app.data.join("remote-control-devices.json"))
        .unwrap();
    let refused = fx.claim(&ticket["proof"]).await;
    assert_eq!(refused.status(), Status::SERVICE_UNAVAILABLE);
    assert!(refused.headers().get(header::SET_COOKIE).is_none());
    drop(held);
    assert_eq!(fx.snapshot(&paired).await["devices"].as_array().unwrap().len(), 1);
    assert_eq!(fx.claim(&ticket["proof"]).await.json::<Value>().await.unwrap()["state"], "approved");
    stop_route(State(fx.app.clone())).await;
}

#[tokio::test]
async fn device_approval_bench_refuses_even_on_an_active_tunnel() {
    let fx = Fixture::new(false).await;
    assert!(!fx.app.device_approval_enabled);
    fx.pair(&fx.first_link).await;
    let response = fx.post(ROOT).send().await.unwrap();
    assert_eq!(response.status(), Status::SERVICE_UNAVAILABLE);
    assert_eq!(response.json::<Value>().await.unwrap()["code"], "approval_unavailable");
    stop_route(State(fx.app.clone())).await;
}

#[tokio::test]
async fn device_approval_local_host_can_approve_and_refuse_pending_requests() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let fx = Fixture::with_port(true, vec![], addr.port()).await;
    let _paired = fx.pair(&fx.first_link).await;
    let local = Router::new()
        .merge(crate::meta::routes())
        .merge(auth::routes())
        .merge(auth::local_routes())
        .layer(from_fn_with_state(fx.app.clone(), auth::admit))
        .with_state(fx.app.clone());
    let base = format!("http://{addr}");
    let local_task = tokio::spawn(async move { axum::serve(listener, local).await.unwrap() });

    let meta: Value = fx.client.get(format!("{base}/api/meta")).send().await.unwrap().json().await.unwrap();
    assert!(meta["capabilities"].as_array().unwrap().iter().any(|cap| cap == "device-approval"));

    // Requester routes remain HTTPS-only and never open on loopback.
    assert_eq!(fx.client.post(format!("{base}{ROOT}")).send().await.unwrap().status(), Status::NOT_FOUND);
    assert_eq!(
        fx.client.post(format!("{base}{CLAIM}")).json(&json!({"proof":"x"})).send().await.unwrap().status(),
        Status::NOT_FOUND
    );
    assert_eq!(
        fx.client.post(format!("{base}{CANCEL}")).json(&json!({"proof":"x"})).send().await.unwrap().status(),
        Status::NOT_FOUND
    );

    let idle: Value = fx.client.get(format!("{base}{ROOT}")).send().await.unwrap().json().await.unwrap();
    assert!(idle["pending"].is_null());
    assert_eq!(idle["devices"], json!([]));

    // Approve a pending tunnel request from the local host.
    let ticket = fx.create().await;
    let pending: Value = fx.client.get(format!("{base}{ROOT}")).send().await.unwrap().json().await.unwrap();
    let id = pending["pending"]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        fx.client
            .post(format!("{base}{DECISION}"))
            .json(&json!({"action":"approve","id":id,"code":"222222"}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        fx.client
            .post(format!("{base}{DECISION}"))
            .json(&json!({"action":"approve","id":id,"code":ticket["code"]}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::NO_CONTENT
    );
    let claimed = fx.claim(&ticket["proof"]).await;
    assert_eq!(claimed.status(), Status::OK);
    let cookie = Fixture::cookie(&claimed);
    assert_eq!(claimed.json::<Value>().await.unwrap()["state"], "approved");
    let inventory = fx.snapshot(&cookie).await;
    assert_eq!(inventory["devices"].as_array().unwrap().len(), 2);
    assert!(inventory["devices"][1].get("approvedBy").is_none());

    local_task.abort();
    stop_route(State(fx.app.clone())).await;

    // Refuse a pending tunnel request from the local host.
    let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = listener2.local_addr().unwrap();
    let fx2 = Fixture::with_port(true, vec![], addr2.port()).await;
    let _paired2 = fx2.pair(&fx2.first_link).await;
    let local2 = Router::new()
        .merge(auth::routes())
        .merge(auth::local_routes())
        .layer(from_fn_with_state(fx2.app.clone(), auth::admit))
        .with_state(fx2.app.clone());
    let base2 = format!("http://{addr2}");
    let local_task2 = tokio::spawn(async move { axum::serve(listener2, local2).await.unwrap() });
    let second = fx2.create().await;
    let pending: Value = fx2.client.get(format!("{base2}{ROOT}")).send().await.unwrap().json().await.unwrap();
    let second_id = pending["pending"]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        fx2.client
            .post(format!("{base2}{DECISION}"))
            .json(&json!({"action":"refuse","id":second_id}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::NO_CONTENT
    );
    assert_eq!(fx2.claim(&second["proof"]).await.json::<Value>().await.unwrap()["state"], "refused");

    local_task2.abort();
    stop_route(State(fx2.app.clone())).await;
}
