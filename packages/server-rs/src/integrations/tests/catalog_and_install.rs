use std::{
    fs,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    http::{StatusCode as Status, header},
    routing::any,
};
use serde_json::{Value, json};
use tokio::sync::Notify;

use super::super::{
    contract::{
        BindingReadOutput, is_integration_docs_url, looks_like_path, parse_binding_read_output, parse_hosts_output,
        parse_install_host_output, parse_status_output,
    },
    reader,
    recognition::recognize_integrations,
};
use super::{Harness, SECRET, binding_authority, entry, ok_offer, ok_status};
use crate::plugin_controls::{
    catalog::{CatalogAvailability, IntegrationCatalog},
    snapshot::{ConfigScope, ControlLocation},
};

#[tokio::test]
async fn integrations_display_uses_known_catalog_while_one_refresh_is_pending() {
    let h = Harness::new().await;
    h.app
        .integration_catalog
        .seed_view_for_test(
            CatalogAvailability::Stale,
            Some("2026-11-30T12:00:00Z".into()),
            IntegrationCatalog { integrations: vec![entry("mail", "api")] },
        )
        .await;

    let hits = Arc::new(AtomicUsize::new(0));
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let fetch = {
        let (hits, started, release) = (hits.clone(), started.clone(), release.clone());
        move || {
            let (hits, started, release) = (hits.clone(), started.clone(), release.clone());
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                started.notify_one();
                release.notified().await;
                Json(json!([]))
            }
        }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/releases", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, Router::new().fallback(any(fetch))).await.unwrap() });
    h.app.integration_catalog.set_releases_url(Some(url)).await;

    let dir = h.dir();
    let read = || h.client.get(h.url("")).query(&[("directory", &dir)]);
    let display = || read().header("prefer", "codenomad-cached-catalog").send();
    let start_time = std::time::Instant::now();
    let (a, b) = tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(display(), display()) })
        .await
        .expect("display reads waited for the held catalog refresh");
    let elapsed = start_time.elapsed();
    eprintln!("Integrations concurrent display pair: {elapsed:?}");
    for response in [a.unwrap(), b.unwrap()] {
        assert_eq!(response.status(), Status::OK);
        let body = response.json::<Value>().await.unwrap();
        assert_eq!(body["integrations"][0]["id"], "mail");
    }
    tokio::time::timeout(Duration::from_secs(2), started.notified()).await.unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    let refresh = read().send();
    tokio::pin!(refresh);
    assert!(tokio::time::timeout(Duration::from_millis(100), &mut refresh).await.is_err());
    release.notify_one();
    let response = tokio::time::timeout(Duration::from_secs(5), refresh).await.unwrap().unwrap();
    let response = response.json::<Value>().await.unwrap();
    assert_eq!(response["catalog"]["state"], "stale");
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    server.abort();
}

#[test]
fn contract_validators_and_docs_url_match_specification() {
    assert!(looks_like_path("/etc/passwd"));
    assert!(looks_like_path("C:\\secret"));
    assert!(looks_like_path("C:secret"));
    assert!(looks_like_path("~private"));
    assert!(looks_like_path("in ~home"));
    assert!(!looks_like_path("Blender 5.2 (scene.blend)"));
    assert!(!looks_like_path("foo:bar"));

    let tree = "https://github.com/NeuralNomadsAI/opencode-integrations/tree/main/integrations/blender";
    let blob =
        "https://github.com/NeuralNomadsAI/opencode-integrations/blob/main/integrations/blender/plugin/README.md";
    assert!(is_integration_docs_url(tree, Some("blender")));
    assert!(is_integration_docs_url(blob, Some("blender")));
    assert!(!is_integration_docs_url(tree, Some("other")));
    assert!(!is_integration_docs_url(&format!("{tree}?x=1"), Some("blender")));
    assert!(!is_integration_docs_url(&tree.replace("https:", "http:"), Some("blender")));
    assert!(!is_integration_docs_url(&tree.replace("github.com", "u@github.com"), Some("blender")));
    assert!(!is_integration_docs_url(
        "https://github.com/NeuralNomadsAI/opencode-integrations/tree/main/integrations/blender/plugin/README.md",
        Some("blender")
    ));

    // `hosts.output` strips secrets and rejects invalid offerIDs.
    let hosts = parse_hosts_output(&json!({ "offers": [ok_offer()], "secret": SECRET })).unwrap();
    assert_eq!(hosts.offers.len(), 1);
    assert!(!serde_json::to_string(&hosts).unwrap().contains(SECRET));
    assert!(
        parse_hosts_output(&json!({ "offers": [{ "offerID": "short", "label": "ok", "protocol": "ok" }] })).is_none()
    );

    // `status.output` accepts open fields and rejects duplicate notices or null optional fields.
    assert!(parse_status_output(&ok_status("blender", "native")).is_some());
    assert!(
        parse_status_output(&json!({
            "contract": 1,
            "integration": { "id": "blender", "version": "0.1.0", "family": "native", "spec": 0 },
            "notices": ["dup_notice", "dup_notice"]
        }))
        .is_none()
    );
    assert!(
        parse_status_output(&json!({
            "contract": 1,
            "integration": { "id": "blender", "version": "0.1.0", "family": "native", "spec": 0 },
            "host": null
        }))
        .is_none()
    );

    // `installHost.output` validates detail length and control chars.
    assert!(parse_install_host_output(&json!({ "outcome": "installed", "detail": "ok" })).is_some());
    assert!(parse_install_host_output(&json!({ "outcome": "installed", "detail": "bad\nline" })).is_none());

    // `bindingRead.output` is closed at every level.
    assert_eq!(
        parse_binding_read_output(&json!({
            "state": "attached",
            "authority": binding_authority(),
            "binding": { "offerID": "offer_123456", "label": "Scene" }
        })),
        Some(BindingReadOutput::Attached { label: "Scene".into() })
    );
    assert!(
        parse_binding_read_output(&json!({
            "state": "none",
            "authority": binding_authority(),
            "extra": true
        }))
        .is_none()
    );
    assert!(
        parse_binding_read_output(&json!({
            "state": "attached",
            "authority": { "serviceGeneration": "g1\n", "registryGeneration": "g2", "revision": 1 },
            "binding": { "offerID": "offer_123456", "label": "Scene" }
        }))
        .is_none()
    );
}

#[tokio::test]
async fn get_integrations_reads_catalog_states_recognition_projection_and_ownership() {
    let h = Harness::new().await;
    let dir = h.dir();

    // 1. Unavailable catalog returns empty list and `no-store`.
    h.app
        .integration_catalog
        .seed_view_for_test(CatalogAvailability::Unavailable, None, IntegrationCatalog::default())
        .await;
    let unavail = h.client.get(h.url("")).query(&[("directory", &dir)]).send().await.unwrap();
    assert_eq!(unavail.status(), Status::OK);
    assert_eq!(unavail.headers()[header::CACHE_CONTROL], "no-store");
    let body: Value = unavail.json().await.unwrap();
    assert_eq!(body["catalog"], json!({ "state": "unavailable" }));
    assert_eq!(body["integrations"], json!([]));
    assert_eq!(body["ambiguousSources"], json!([]));

    // 2. Loaded native + API + absent + non-conforming + unsupported + failed + ambiguous.
    let mut bad_docs_entry = entry("mail", "api");
    bad_docs_entry.docs = "https://github.com/NeuralNomadsAI/opencode-integrations/tree/main/integrations/other".into();
    h.app
        .integration_catalog
        .seed_view_for_test(
            CatalogAvailability::Fresh,
            Some("2026-10-31T00:00:00.000Z".into()),
            IntegrationCatalog {
                integrations: vec![entry("fixture", "native"), bad_docs_entry, entry("other", "api")],
            },
        )
        .await;
    fs::write(&h.global_file, r#"{"plugins":["@neuralnomads/opencode-fixture@0.1.0","@neuralnomads/opencode-mail"]}"#)
        .unwrap();
    {
        let mut m = h.mock.lock().unwrap();
        m.runtime = vec![
            json!({
                "id": "neuralnomads.fixture",
                "features": { "rpc": true },
                "source": { "type": "package", "target": "@neuralnomads/opencode-fixture@0.1.0", "version": "0.1.0", "outdated": true },
                "state": { "status": "active" }
            }),
            json!({
                "id": "neuralnomads.mail",
                "features": { "rpc": true },
                "source": { "type": "package", "target": "@neuralnomads/opencode-mail", "version": "0.2.0" },
                "state": { "status": "active" }
            }),
        ];
        m.rpc_outputs.insert(
            ("neuralnomads.mail".into(), "status".into()),
            (
                Status::OK,
                json!({
                    "output": {
                        "contract": 1,
                        "integration": { "id": "mail", "version": "0.2.0", "family": "api", "spec": 0 },
                        "connection": { "state": "connected", "offers": 2, "attachedSessions": 3 }
                    }
                }),
            ),
        );
    }

    let resp = h.client.get(h.url("")).query(&[("directory", &dir)]).send().await.unwrap();
    assert_eq!(resp.status(), Status::OK);
    assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
    let text = resp.text().await.unwrap();
    assert!(!text.contains("attachedSessions"));
    assert!(!text.contains(SECRET));
    let val: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(val["catalog"], json!({ "state": "fresh", "fetchedAt": "2026-10-31T00:00:00.000Z" }));

    let items = val["integrations"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    // Native `fixture`: `offers` preserved, `state` omitted from connection; `docs` kept; `outdated: true`.
    assert_eq!(items[0]["id"], "fixture");
    assert_eq!(items[0]["state"], "ok");
    assert_eq!(items[0]["outdated"], true);
    assert_eq!(items[0]["status"]["connection"], json!({ "offers": 1 }));
    assert!(items[0].get("docs").is_some());
    assert_eq!(items[0]["configuredSources"].as_array().unwrap().len(), 1);
    // API `mail`: `state: "connected"` preserved, `offers` omitted; mismatched `docs` omitted.
    assert_eq!(items[1]["id"], "mail");
    assert_eq!(items[1]["state"], "ok");
    assert_eq!(items[1]["status"]["connection"], json!({ "state": "connected" }));
    assert!(items[1].get("docs").is_none());
    // Absent `other`.
    assert_eq!(items[2]["id"], "other");
    assert_eq!(items[2]["state"], "absent");
    assert_eq!(items[2]["configured"], false);

    // 3. Shared/ambiguous source: neither integration is attributed, `ambiguousSources` lists the row once, no RPC.
    fs::write(&h.global_file, r#"{"plugins":["@neuralnomads/opencode-mail"]}"#).unwrap();
    {
        let mut m = h.mock.lock().unwrap();
        m.rpc_calls.clear();
        m.runtime = vec![json!({
            "id": "neuralnomads.fixture",
            "features": { "rpc": true },
            "source": { "type": "package", "target": "@neuralnomads/opencode-mail", "version": "0.1.0" },
            "state": { "status": "active" }
        })];
    }
    let amb: Value = h.client.get(h.url("")).query(&[("directory", &dir)]).send().await.unwrap().json().await.unwrap();
    assert_eq!(amb["ambiguousSources"], json!([{ "scope": "global", "entryIndex": 0 }]));
    assert_eq!(amb["integrations"][0]["ambiguous"], true);
    assert_eq!(amb["integrations"][0]["state"], "non-conforming");
    assert_eq!(amb["integrations"][0]["plugin"], json!({ "declared": false }));
    assert_eq!(amb["integrations"][1]["ambiguous"], true);
    assert_eq!(amb["integrations"][1]["state"], "non-conforming");
    assert!(h.mock.lock().unwrap().rpc_calls.is_empty());

    // 4. Foreign Location refused with 403 and no-store; bad query -> 400 and no-store.
    let foreign = h.root.join("outside");
    fs::create_dir_all(&foreign).unwrap();
    let r403 = h.client.get(h.url("")).query(&[("directory", foreign.to_str().unwrap())]).send().await.unwrap();
    assert_eq!(r403.status(), Status::FORBIDDEN);
    assert_eq!(r403.headers()[header::CACHE_CONTROL], "no-store");

    let r400 = h.client.get(h.url("")).query(&[("directory", dir.as_str()), ("extra", "1")]).send().await.unwrap();
    assert_eq!(r400.status(), Status::BAD_REQUEST);
    assert_eq!(r400.headers()[header::CACHE_CONTROL], "no-store");

    // 5. Connection replaced during RPC fails with 503 after RPC.
    h.seed_loaded_fixture().await;
    let app_clone = h.app.clone();
    let other_addr: SocketAddr = ([127, 0, 0, 1], 9).into();
    h.mock.lock().unwrap().on_rpc = Some(Arc::new(move |_, _| {
        app_clone.native.replace_test_endpoint(other_addr);
    }));
    let r503 = h.client.get(h.url("")).query(&[("directory", &dir)]).send().await.unwrap();
    assert_eq!(r503.status(), Status::SERVICE_UNAVAILABLE);
    assert_eq!(r503.headers()[header::CACHE_CONTROL], "no-store");
}

#[tokio::test]
async fn post_install_enforces_catalog_scope_duplicates_validation_and_post_write_uncertainty() {
    let h = Harness::new().await;
    let dir = h.dir();

    // 1. Unavailable catalog -> 503 unavailable.
    h.app
        .integration_catalog
        .seed_view_for_test(CatalogAvailability::Unavailable, None, IntegrationCatalog::default())
        .await;
    let r = h
        .client
        .post(h.url("/fixture/install"))
        .query(&[("directory", &dir)])
        .json(&json!({ "scope": "global" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), Status::SERVICE_UNAVAILABLE);
    assert_eq!(r.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(r.json::<Value>().await.unwrap()["code"], "unavailable");

    // 2. Valid stale catalog allows install, rejects unknown (404) and native-in-project (422 global-only).
    h.app
        .integration_catalog
        .seed_view_for_test(
            CatalogAvailability::Stale,
            Some("2026-10-01T00:00:00.000Z".into()),
            IntegrationCatalog { integrations: vec![entry("fixture", "native"), entry("mail", "api")] },
        )
        .await;

    let unknown = h
        .client
        .post(h.url("/houdini/install"))
        .query(&[("directory", &dir)])
        .json(&json!({ "scope": "global" }))
        .send()
        .await
        .unwrap();
    assert_eq!(unknown.status(), Status::NOT_FOUND);
    assert_eq!(unknown.json::<Value>().await.unwrap()["code"], "not-found");

    let global_only = h
        .client
        .post(h.url("/fixture/install"))
        .query(&[("directory", &dir)])
        .json(&json!({ "scope": "project" }))
        .send()
        .await
        .unwrap();
    assert_eq!(global_only.status(), Status::UNPROCESSABLE_ENTITY);
    assert_eq!(global_only.json::<Value>().await.unwrap()["code"], "global-only");
    assert!(!h.project_file.exists());

    // 3. Reinstall after removal preserving retained `id`/`-id` rules succeeds.
    fs::write(&h.global_file, r#"{"plugins":["-neuralnomads.fixture","neuralnomads.fixture"],"keep":true}"#).unwrap();
    let ok = h
        .client
        .post(h.url("/fixture/install"))
        .query(&[("directory", &dir)])
        .json(&json!({ "scope": "global" }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), Status::OK);
    assert_eq!(ok.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(
        ok.json::<Value>().await.unwrap(),
        json!({ "scope": "global", "spec": "@neuralnomads/opencode-fixture@^0.1", "reloadPending": true })
    );
    let written: Value = serde_json::from_str(&fs::read_to_string(&h.global_file).unwrap()).unwrap();
    assert_eq!(
        written["plugins"],
        json!(["-neuralnomads.fixture", "neuralnomads.fixture", "@neuralnomads/opencode-fixture@^0.1"])
    );

    // 4. Duplicate install refused with 409 duplicate.
    let dup = h
        .client
        .post(h.url("/fixture/install"))
        .query(&[("directory", &dir)])
        .json(&json!({ "scope": "global" }))
        .send()
        .await
        .unwrap();
    assert_eq!(dup.status(), Status::CONFLICT);
    assert_eq!(dup.json::<Value>().await.unwrap()["code"], "duplicate");

    // 5. Concurrent API installs serialize: one 200, one 409 duplicate.
    let (a, b) = tokio::join!(
        h.client.post(h.url("/mail/install")).query(&[("directory", &dir)]).json(&json!({ "scope": "global" })).send(),
        h.client.post(h.url("/mail/install")).query(&[("directory", &dir)]).json(&json!({ "scope": "project" })).send(),
    );
    let mut codes = [a.unwrap().status(), b.unwrap().status()];
    codes.sort();
    assert_eq!(codes, [Status::OK, Status::CONFLICT]);

    // 6. Strict 400 validation: extra fields, missing body, workspaceID, invalid integrationId.
    for (path_suffix, query, body_opt) in [
        ("/fixture/install", vec![("directory", dir.as_str())], Some(json!({ "scope": "global", "spec": "evil@1" }))),
        ("/fixture/install", vec![("directory", dir.as_str())], Some(json!({ "scope": "inline" }))),
        ("/fixture/install", vec![("directory", dir.as_str())], None),
        (
            "/fixture/install",
            vec![("directory", dir.as_str()), ("workspaceID", "x")],
            Some(json!({ "scope": "global" })),
        ),
        ("/Fixture/install", vec![("directory", dir.as_str())], Some(json!({ "scope": "global" }))),
    ] {
        let mut req = h.client.post(h.url(path_suffix)).query(&query);
        if let Some(b) = body_opt {
            req = req.json(&b);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status(), Status::BAD_REQUEST, "{path_suffix} {query:?}");
        assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(
            resp.json::<Value>().await.unwrap(),
            json!({ "error": "Invalid integration install request", "code": "invalid" })
        );
    }

    // 7. Ownership is checked before any catalog-derived refusal.
    let foreign = h.root.join("foreign");
    fs::create_dir_all(&foreign).unwrap();
    let f403 = h
        .client
        .post(h.url("/houdini/install"))
        .query(&[("directory", foreign.to_str().unwrap())])
        .json(&json!({ "scope": "global" }))
        .send()
        .await
        .unwrap();
    assert_eq!(f403.status(), Status::FORBIDDEN);
    assert_eq!(f403.json::<Value>().await.unwrap()["code"], "forbidden");

    // 8. Uncoded write conflict (e.g. worktree deletion fence) maps to `409 stale`, not `duplicate`.
    let h_stale = Harness::new().await;
    let dir_stale = h_stale.dir();
    h_stale
        .app
        .integration_catalog
        .seed_for_test(IntegrationCatalog { integrations: vec![entry("mail", "api")] })
        .await;
    let _fence =
        crate::worktrees::fence::block(&[crate::worktrees::fence::identity(&h_stale.project_dir)]).await.unwrap();
    let stale_resp = h_stale
        .client
        .post(h_stale.url("/mail/install"))
        .query(&[("directory", &dir_stale)])
        .json(&json!({ "scope": "project" }))
        .send()
        .await
        .unwrap();
    assert_eq!(stale_resp.status(), Status::CONFLICT);
    assert_eq!(stale_resp.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(stale_resp.json::<Value>().await.unwrap()["code"], "stale");

    // 9. Post-write authority loss (principal revoked or directory replaced) maps to `503 uncertain`.
    let h_uncertain = Harness::new().await;
    let dir_uncertain = h_uncertain.dir();
    h_uncertain
        .app
        .integration_catalog
        .seed_for_test(IntegrationCatalog { integrations: vec![entry("mail", "api")] })
        .await;
    let principal = tokio_util::sync::CancellationToken::new();
    let revoke = principal.clone();
    let uncertain_err = super::super::install::install_with_after_write(
        &h_uncertain.app,
        &h_uncertain.ws_id.to_string(),
        "mail",
        &dir_uncertain,
        crate::opencode_settings::Scope::Global,
        Some(principal),
        Box::new(move || revoke.cancel()),
    )
    .await
    .err();
    assert_eq!(uncertain_err, Some(super::super::install::InstallError::Uncertain));
    assert!(
        fs::read_to_string(&h_uncertain.global_file).unwrap().contains("@neuralnomads/opencode-mail@^0.1"),
        "write occurred before post-write refusal"
    );

    // Post-write directory identity swap (directory replaced on disk after commit) -> `503 uncertain`.
    let h_swap = Harness::new().await;
    let dir_swap = h_swap.dir();
    h_swap.app.integration_catalog.seed_for_test(IntegrationCatalog { integrations: vec![entry("mail", "api")] }).await;
    let swapped_dir = h_swap.project_dir.clone();
    let moved_dir = h_swap.root.join("project-moved");
    let swap_err = super::super::install::install_with_after_write(
        &h_swap.app,
        &h_swap.ws_id.to_string(),
        "mail",
        &dir_swap,
        crate::opencode_settings::Scope::Global,
        None,
        Box::new(move || {
            fs::rename(&swapped_dir, &moved_dir).unwrap();
            fs::create_dir_all(&swapped_dir).unwrap();
        }),
    )
    .await
    .err();
    assert_eq!(swap_err, Some(super::super::install::InstallError::Uncertain));

    // Pre-write directory identity swap during `sources::add_pinned` -> `403 forbidden`, nothing written!
    let h_pre = Harness::new().await;
    let dir_pre = h_pre.dir();
    h_pre.app.integration_catalog.seed_for_test(IntegrationCatalog { integrations: vec![entry("mail", "api")] }).await;
    let cfg_reads = Arc::new(AtomicUsize::new(0));
    let cfg_reads_cb = cfg_reads.clone();
    let pre_dir = h_pre.project_dir.clone();
    let pre_moved = h_pre.root.join("project-pre-moved");
    h_pre.mock.lock().unwrap().on_config_read = Some(Arc::new(move || {
        // 1st config read is initial `install::read_bound`; 2nd is inside `sources::add_pinned`.
        if cfg_reads_cb.fetch_add(1, Ordering::SeqCst) == 1 {
            fs::rename(&pre_dir, &pre_moved).unwrap();
            fs::create_dir_all(&pre_dir).unwrap();
        }
    }));
    let pre_resp = h_pre
        .client
        .post(h_pre.url("/mail/install"))
        .query(&[("directory", &dir_pre)])
        .json(&json!({ "scope": "global" }))
        .send()
        .await
        .unwrap();
    assert_eq!(pre_resp.status(), Status::FORBIDDEN);
    assert_eq!(pre_resp.json::<Value>().await.unwrap()["code"], "forbidden");
    assert!(!h_pre.global_file.exists(), "swapped location must not be written before commit");
}

#[tokio::test]
async fn audit_prefs_slow_statuses_keep_inventory_within_client_deadline() {
    // At four concurrent RPCs, 12 stalled calls take 24s; a fourth full wave would take 32s.
    for (slow, ready) in [(12, 0), (13, 0), (13, 1)] {
        check_slow_inventory(slow, ready).await;
    }
}

async fn check_slow_inventory(slow: usize, ready: usize) {
    let h = Harness::new().await;
    let entries: Vec<_> = (0..slow + ready).map(|i| entry(&format!("app{i}"), "api")).collect();
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    {
        let mut mock = h.mock.lock().unwrap();
        mock.runtime = entries
            .iter()
            .map(
                |e| json!({"id":e.plugin, "source":{"type":"package","target":e.package}, "state":{"status":"active"}}),
            )
            .collect();
        for e in &entries {
            mock.rpc_outputs
                .insert((e.rpc.clone(), "status".into()), (Status::OK, json!({"output": ok_status(&e.id, &e.family)})));
        }
        mock.hang_rpc = Some(("status".into(), entered.clone(), release.clone()));
    }
    h.app.integration_catalog.seed_for_test(IntegrationCatalog { integrations: entries }).await;
    // Same deadline as the client GET (codenomad-client/src/http/mod.rs).
    let request = h.client.get(h.url("")).query(&[("directory", h.dir())]).timeout(Duration::from_secs(30));
    let read = tokio::spawn(request.send());
    if ready == 1 {
        release.notify_one();
    }
    // Keep real time for loopback I/O so Tokio cannot auto-advance past a pending response.
    for wave in 1..=3 {
        let expected = 4 * wave + ready;
        tokio::time::timeout(Duration::from_secs(3), async {
            while h.mock.lock().unwrap().rpc_calls.len() < expected {
                entered.notified().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(h.mock.lock().unwrap().rpc_calls.len(), expected);
        tokio::time::pause();
        tokio::time::advance(Duration::from_millis(8100)).await;
        tokio::time::resume();
    }
    let body = read.await.unwrap().expect("inventory lost to slow status RPCs").json::<Value>().await.unwrap();
    let items = body["integrations"].as_array().unwrap();
    assert_eq!(items.len(), slow + ready);
    assert_eq!(items.iter().filter(|item| item["state"] == "unknown").count(), slow);
    assert_eq!(items.iter().filter(|item| item["state"] == "ok").count(), ready);
}

#[tokio::test]
async fn recognition_handles_alias_git_and_timeout_status() {
    let h = Harness::new().await;
    let dir = h.dir();
    h.app
        .integration_catalog
        .seed_for_test(IntegrationCatalog { integrations: vec![entry("fixture", "native")] })
        .await;
    fs::write(&h.global_file, r#"{"plugins":["fx@npm:@neuralnomads/opencode-fixture@0.1.0"]}"#).unwrap();
    h.mock.lock().unwrap().runtime = vec![json!({
        "id": "neuralnomads.fixture",
        "features": { "rpc": true },
        "source": { "type": "package", "target": "fx@npm:@neuralnomads/opencode-fixture@0.1.0", "version": "0.1.0" },
        "state": { "status": "active" }
    })];
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    h.mock.lock().unwrap().hang_rpc = Some(("status".into(), entered, release.clone()));

    let res = reader::read_with_timeout(
        &h.app,
        &h.ws_id.to_string(),
        &ControlLocation::new(dir.clone(), None),
        None,
        Duration::from_millis(40),
    )
    .await
    .unwrap();
    release.notify_waiters();
    assert_eq!(res.integrations.len(), 1);
    assert_eq!(res.integrations[0].state, reader::IntegrationRuntimeState::Unknown);
    assert!(res.integrations[0].configured);
    assert_eq!(res.integrations[0].scopes, vec!["global"]);

    // Sanity check `recognize_integrations` directly on a failed single-source package.
    let snap = crate::plugin_controls::engine::read(
        &h.app,
        &h.ws_id.to_string(),
        &ControlLocation::new(dir, None),
        None,
        None,
    )
    .await
    .unwrap();
    let rec = recognize_integrations(&IntegrationCatalog { integrations: vec![entry("fixture", "native")] }, &snap);
    assert_eq!(rec.len(), 1);
    assert_eq!(rec[0].scopes, vec![ConfigScope::Global]);
}

#[test]
fn same_config_path_normalizes_windows_casing_and_separators_only() {
    assert!(reader::same_config_path(
        r"C:\Users\Admin\.config\opencode\opencode.jsonc",
        "c:/users/admin/.config/opencode/opencode.jsonc",
    ));
    assert!(reader::same_config_path(
        r"\\Server\Share\opencode\opencode.jsonc",
        r"\\server/SHARE/opencode/opencode.jsonc",
    ));
    assert!(reader::same_config_path(
        "/home/admin/.config/opencode/opencode.jsonc",
        "/home/admin/.config/opencode/opencode.jsonc",
    ));
    assert!(!reader::same_config_path(
        "/Home/admin/.config/opencode/opencode.jsonc",
        "/home/admin/.config/opencode/opencode.jsonc",
    ));
}

#[cfg(windows)]
#[tokio::test]
async fn reader_correlates_configured_refs_across_windows_path_casing_and_separators() {
    let h = Harness::new().await;
    let dir = h.dir();
    h.app
        .integration_catalog
        .seed_for_test(IntegrationCatalog { integrations: vec![entry("fixture", "native")] })
        .await;
    fs::write(&h.global_file, r#"{"plugins":["@neuralnomads/opencode-fixture@0.1.0","-neuralnomads.fixture"]}"#)
        .unwrap();
    // Simulate a daemon returning lowercase forward-slashed document paths while resolved targets keep native Win32 spelling.
    let alt_spelling = h.global_file.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    h.mock.lock().unwrap().global_file = alt_spelling.into();

    let res = reader::read(&h.app, &h.ws_id.to_string(), &ControlLocation::new(dir, None), None, true).await.unwrap();
    assert_eq!(res.integrations.len(), 1);
    let view = &res.integrations[0];
    assert_eq!(view.state, reader::IntegrationRuntimeState::Inactive);
    assert_eq!(view.configured_sources.len(), 1);
    assert_eq!(view.configured_sources[0].scope, "global");
    assert_eq!(view.configured_sources[0].entry_index, 0);
    assert!(view.configured_sources[0].expected_revision.is_some());
    assert_eq!(view.configured_rules.len(), 1);
    assert_eq!(view.configured_rules[0].scope, "global");
    assert_eq!(view.configured_rules[0].entry_index, 1);
    assert!(view.configured_rules[0].expected_revision.is_some());
}
