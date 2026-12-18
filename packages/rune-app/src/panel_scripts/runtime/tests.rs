use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

use codenomad_client::panel_scripts::Package;
use codenomad_panel_script::{Services, data};
use rune::{ImageCache, Tx};

use super::{
    Lent,
    actions::{valid_http_url, valid_workspace_rel_path},
    build_panel,
    cache::MAX_CACHED_IMAGES,
    viewport::{backend_is_local_loopback, strip_host_loopback_endpoints},
};
use crate::{State, backend::Backend};

#[test]
fn follow_session_clears_image_caches_and_lru_eviction_preserves_inflight_sentinels() {
    let backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
    let session = Rc::new(RefCell::new(Some("ses-1".to_owned())));
    let wake: codenomad_client::Wake = Arc::new(|| {});
    let lent = Lent {
        backend,
        id: "test.design".into(),
        digest: "d1".into(),
        shared: Arc::default(),
        session: session.clone(),
        cache: ImageCache::new(wake.clone()),
        images: RefCell::default(),
        viewport_images: RefCell::default(),
        ready: Cell::new(0),
        wake,
    };
    lent.follow_session();

    // Seed cached bytes and decoded image entries, including an in-flight (None) sentinel.
    let sample = Arc::<[u8]>::from(vec![0u8; 8]);
    {
        let mut bytes = lent.shared.bytes.lock().unwrap();
        bytes.insert_pending("inflight-img".into());
        for i in 0..160 {
            bytes.insert_settled(format!("img-{i}"), sample.clone());
        }
        assert_eq!(
            bytes.settled_len(),
            MAX_CACHED_IMAGES,
            "settled byte cache must cap at MAX_CACHED_IMAGES via per-entry eviction"
        );
        assert!(
            bytes.contains_key("inflight-img"),
            "per-entry eviction must never wipe in-flight None deduplication sentinels"
        );
        assert!(
            bytes.contains_key("img-159") && !bytes.contains_key("img-0"),
            "oldest settled entries are evicted while recent ones stay cached"
        );
    }
    lent.images
        .borrow_mut()
        .insert("img-159".into(), lent.cache.load(sample.clone()));

    // Switching conversations must drop cached image bytes and decoded handles so neither
    // RAM nor transient failed entries accumulate across sessions.
    *session.borrow_mut() = Some("ses-2".to_owned());
    lent.follow_session();
    assert!(
        lent.shared.bytes.lock().unwrap().is_empty(),
        "follow_session must clear shared image byte cache on conversation switch"
    );
    assert!(
        lent.images.borrow().is_empty(),
        "follow_session must clear decoded image handles on conversation switch"
    );

    // Filling more than 128 cached image lookups evicts only the oldest decoded handles (LRU),
    // keeping hot entries instead of wiping the whole cache.
    {
        let mut bytes = lent.shared.bytes.lock().unwrap();
        bytes.insert_pending("sentinel-2".into());
        for i in 0..128 {
            bytes.insert_settled(format!("bounded-{i}"), sample.clone());
        }
    }
    for i in 0..128 {
        let target = data(&serde_json::json!({ "digest": format!("bounded-{i}") }));
        assert!(lent.image(&target, false).is_some());
    }
    // Touch bounded-0 so it becomes most recently used before adding 12 more settled entries.
    let hot = data(&serde_json::json!({ "digest": "bounded-0" }));
    assert!(lent.image(&hot, false).is_some());
    for i in 128..140 {
        lent.shared
            .bytes
            .lock()
            .unwrap()
            .insert_settled(format!("bounded-{i}"), sample.clone());
        let target = data(&serde_json::json!({ "digest": format!("bounded-{i}") }));
        assert!(lent.image(&target, false).is_some());
    }
    {
        let decoded = lent.images.borrow();
        assert_eq!(
            decoded.len(),
            MAX_CACHED_IMAGES,
            "LRU decoded cache must stay at 128 entries instead of clearing all handles"
        );
        assert!(
            decoded.contains_key("bounded-0"),
            "recently accessed image must remain cached under LRU eviction"
        );
        assert!(
            !decoded.contains_key("bounded-1"),
            "least recently used image must be evicted"
        );
    }
    assert!(
        lent.shared.bytes.lock().unwrap().contains_key("sentinel-2"),
        "in-flight None sentinel must survive settled evictions"
    );

    // Dropping Lent releases shared cached bytes and sets closed.
    let shared = lent.shared.clone();
    drop(lent);
    assert!(shared.closed.load(std::sync::atomic::Ordering::SeqCst));
    assert!(
        shared.bytes.lock().unwrap().is_empty(),
        "Drop for Lent must clear shared image bytes"
    );
}

#[test]
fn viewport_input_when_direct_stream_is_full_does_not_fall_back_to_http() {
    use crate::files::test_http::Http;
    use tokio::sync::mpsc;

    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.workspace = "ws-1".into();
        backend.session = "ses-1".into();
        let session = Rc::new(RefCell::new(Some("ses-1".to_owned())));
        let wake: codenomad_client::Wake = Arc::new(|| {});

        let pkg = Package {
            id: "neuralnomads.usd".into(),
            name: "USD".into(),
            version: "0.1.0".into(),
            api_version: 1,
            digest: "d1".into(),
            author: "NeuralNomadsAI".into(),
            license: "MIT".into(),
            repository: "https://github.com/NeuralNomadsAI/opencode-integrations".into(),
            description: String::new(),
            permissions: vec!["session.context".into(), "integration.viewport".into()],
            enabled: true,
            integration_id: None,
            plugin_id: None,
        };
        let script = r#"
            const ui = require('@rune/ui');
            const cn = require('@codenomad');
            let results = [];
            module.exports = {
                sendInput() {
                    cn.viewport.input({ integration: "usd", kind: "orbit", dx: 1 }).then((r) => {
                        results.push(r ? `${r.status}:${Boolean(r.direct)}` : "null");
                    });
                },
                results() { return results.join(","); },
                render() { return ui.text("vp"); }
            };
        "#;
        let (panel, lent) = build_panel::<State>(
            backend,
            &pkg,
            vec![("init.js".to_owned(), script.to_owned())],
            session,
            false,
            &wake,
            |s: &mut State| &mut s.panel_scripts.fields,
        );
        lent.follow_session();

        // Attach a direct stream with a 1-slot queue that is already full.
        let (tx, rx) = mpsc::channel::<String>(1);
        tx.try_send("{\"kind\":\"orbit\"}\n".into()).unwrap();
        lent.shared.direct_streams.lock().unwrap().insert(
            "usd".into(),
            super::super::viewport_stream::DirectStream::test_stream(
                Some("ses-1".into()),
                tx,
                Some(vec!["orbit".into()]),
            ),
        );

        let mut rune_tx = Tx::default();
        panel.script().call("sendInput", []).unwrap();
        panel.script().poll(0.01, &mut rune_tx);
        assert_eq!(
            panel.script().query("results", []).unwrap().as_str(),
            Some("dropped:true"),
            "full direct stream must complete as dropped without HTTP fallback"
        );

        // Confirm no HTTP call was spawned when the direct stream queue was full.
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(60), http.accept())
                .await
                .is_err(),
            "full direct stream must never fall back to HTTP viewport.input"
        );

        // Dropping the receiver closes the stream; the next input must fall back to HTTP.
        drop(rx);
        panel.script().call("sendInput", []).unwrap();
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("POST /api/panel-scripts/neuralnomads.usd/call ")
        );
        assert_eq!(req.body["method"], "viewport.input");
        req.reply(200, serde_json::json!({ "status": "ok" })).await;
        for _ in 0..40 {
            panel.script().poll(0.05, &mut rune_tx);
            if panel.script().query("results", []).unwrap().as_str()
                == Some("dropped:true,ok:false")
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert_eq!(
            panel.script().query("results", []).unwrap().as_str(),
            Some("dropped:true,ok:false")
        );
    });
}

#[test]
fn backend_is_local_loopback_rejects_https_wildcard_and_paired() {
    let with_base = |base: &str| {
        let mut backend = Backend::unauthenticated("http://127.0.0.1:9899/").unwrap();
        backend.base = base.to_owned();
        backend
    };
    assert!(backend_is_local_loopback(&with_base(
        "http://127.0.0.1:9899/"
    )));
    assert!(backend_is_local_loopback(&with_base(
        "http://localhost:9899/"
    )));
    assert!(backend_is_local_loopback(&with_base("http://[::1]:9899/")));
    assert!(!backend_is_local_loopback(&with_base(
        "https://127.0.0.1:9898/"
    )));
    assert!(!backend_is_local_loopback(&with_base(
        "https://localhost:9898/"
    )));
    assert!(!backend_is_local_loopback(&with_base(
        "http://0.0.0.0:9899/"
    )));
    assert!(!backend_is_local_loopback(&with_base(
        "http://192.168.1.5:9899/"
    )));

    let mut paired = Backend::connect_with_device_cookie("https://127.0.0.1:9898/", "tok").unwrap();
    paired.base = "http://127.0.0.1:9899/".to_owned();
    assert!(!backend_is_local_loopback(&paired));

    let mut value = serde_json::json!({
        "status": "ready",
        "direct_stream": { "port": 49152, "token": "secret" },
        "local_rgba": { "port": 49153, "path": "/api/frame", "token": "secret2" },
    });
    strip_host_loopback_endpoints(&mut value);
    assert_eq!(value, serde_json::json!({ "status": "ready" }));
}

#[test]
fn validates_panel_link_urls_and_workspace_paths() {
    assert_eq!(
        valid_http_url("https://example.com/docs"),
        Some("https://example.com/docs".into())
    );
    assert_eq!(
        valid_http_url("http://127.0.0.1:3000/"),
        Some("http://127.0.0.1:3000/".into())
    );
    assert!(valid_http_url("javascript:alert(1)").is_none());
    assert!(valid_http_url("file:///etc/passwd").is_none());
    assert!(valid_http_url("https://user:pass@example.com/").is_none());

    assert_eq!(
        valid_workspace_rel_path("./docs/plan.md"),
        Some("docs/plan.md".into())
    );
    assert_eq!(
        valid_workspace_rel_path("src\\main.rs"),
        Some("src/main.rs".into())
    );
    assert!(valid_workspace_rel_path("/etc/passwd").is_none());
    assert!(valid_workspace_rel_path("C:\\Windows\\win.ini").is_none());
    assert!(valid_workspace_rel_path("../secret.txt").is_none());
    assert!(valid_workspace_rel_path("a/../../b").is_none());
    assert!(valid_workspace_rel_path("   ").is_none());
}
