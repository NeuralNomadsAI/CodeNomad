//! Free-path discovery tests for the self-updater's free sources. The raw-TCP loopback
//! fixtures serve github.com's free endpoints (`releases/latest` redirect, `releases.atom`,
//! release-asset probes) and count api-shaped requests (paths under `/repos/`) for the
//! zero-quota assertions.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use ring::signature::Ed25519KeyPair;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::tests::{sign_test_bytes, test_keypair};
use super::*;

fn ok_reply(body: &[u8]) -> Vec<u8> {
    let mut reply =
        format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len()).into_bytes();
    reply.extend_from_slice(body);
    reply
}

fn not_found_reply() -> Vec<u8> {
    b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_vec()
}

fn redirect_reply(location: &str) -> Vec<u8> {
    format!("HTTP/1.1 302 Found\r\nlocation: {location}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").into_bytes()
}

/// A signed stable manifest (+ detached signature) for `version`, with a real archive URL,
/// sha256, and signatures so run()'s verify tail accepts it; check-only never downloads
/// the archive itself.
fn signed_manifest(base: &str, target: &str, kp: &Ed25519KeyPair, key_id: [u8; 8], version: &str) -> (Vec<u8>, String) {
    let archive = b"unused archive payload: check-only never downloads it";
    let archive_sig = sign_test_bytes(kp, key_id, archive, "srv.tar.gz", version);
    let manifest = serde_json::to_vec(&json!({
        "version": version,
        "platforms": {
            target: {
                "url": format!("{base}/NeuralNomadsAI/CodeNomad/releases/download/v{version}/srv.tar.gz"),
                "signature": archive_sig,
                "sha256": hex_sha256(archive),
            }
        }
    }))
    .unwrap();
    let manifest_sig = sign_test_bytes(kp, key_id, &manifest, "latest-rune.json", version);
    (manifest, manifest_sig)
}

/// One stable release entry for an API fallback page, with or without the manifest asset.
fn stable_release(version: &str, published_at: &str, with_manifest: bool) -> serde_json::Value {
    let assets = if with_manifest {
        vec![json!({"name": "latest-rune.json"}), json!({"name": "latest-rune.json.sig"})]
    } else {
        vec![json!({"name": "other-asset.bin"})]
    };
    json!({
        "tag_name": format!("v{version}"),
        "draft": false,
        "prerelease": false,
        "published_at": published_at,
        "assets": assets,
    })
}

fn free_ctx(base: &str, exe_path: &std::path::Path, pub_b64: &str, target: &str) -> Context {
    Context {
        api_base: base.to_owned(),
        download_base: base.to_owned(),
        repo: "NeuralNomadsAI/CodeNomad".into(),
        current_version: "1.2.1".into(),
        target: target.to_owned(),
        pubkey_raw: pub_b64.to_owned(),
        exe_path: exe_path.to_path_buf(),
        feed: Feed::Stable,
        check_only: true,
        allow_loopback_http: true,
    }
}

async fn read_request_path(sock: &mut tokio::net::TcpStream) -> String {
    let mut buf = [0u8; 4096];
    let n = sock.read(&mut buf).await.unwrap_or(0);
    String::from_utf8_lossy(&buf[..n]).split_whitespace().nth(1).unwrap_or("").to_owned()
}

#[tokio::test]
async fn stable_check_uses_free_redirect_and_probe_with_zero_api_requests() {
    let (kp, key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-free-happy");
    let exe_path = root.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    fs::write(&exe_path, b"old").unwrap();
    let target = current_server_target().unwrap_or("linux-x86_64-server");

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let (manifest_bytes, manifest_sig) = signed_manifest(&base, target, &kp, key_id, "1.3.0");
    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let path = read_request_path(&mut sock).await;
            let reply = if path.starts_with("/repos/") {
                hits_srv.fetch_add(1, Ordering::SeqCst);
                not_found_reply()
            } else if path == "/NeuralNomadsAI/CodeNomad/releases/latest" {
                redirect_reply("/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0")
            } else if path.starts_with("/NeuralNomadsAI/CodeNomad/releases/tag/") {
                ok_reply(b"")
            } else if path.ends_with("/latest-rune.json") {
                ok_reply(&manifest_bytes)
            } else if path.ends_with("/latest-rune.json.sig") {
                ok_reply(manifest_sig.as_bytes())
            } else {
                not_found_reply()
            };
            let _ = sock.write_all(&reply).await;
        }
    });

    let ctx = free_ctx(&base, &exe_path, &pub_b64, target);
    let outcome = run(&ctx).await.unwrap();
    assert_eq!(outcome, Outcome::Available { current: "1.2.1".into(), next: "1.3.0".into(), tag: "v1.3.0".into() });
    assert_eq!(hits.load(Ordering::SeqCst), 0, "stable check must not spend any api.github.com request");
    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn stable_free_redirect_to_unexpected_host_falls_back_to_api_walk() {
    let (kp, key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-free-evil-redirect");
    let exe_path = root.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    fs::write(&exe_path, b"old").unwrap();
    let target = current_server_target().unwrap_or("linux-x86_64-server");

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let (manifest_bytes, manifest_sig) = signed_manifest(&base, target, &kp, key_id, "1.3.0");
    let releases_json = serde_json::to_vec(&json!([stable_release("1.3.0", "2026-12-03T11:00:00Z", true)])).unwrap();
    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let path = read_request_path(&mut sock).await;
            let reply = if path.starts_with("/repos/") {
                hits_srv.fetch_add(1, Ordering::SeqCst);
                if path.contains("/releases?per_page=100") { ok_reply(&releases_json) } else { not_found_reply() }
            } else if path == "/NeuralNomadsAI/CodeNomad/releases/latest" {
                redirect_reply("https://evil.example/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0")
            } else if path.ends_with("/latest-rune.json") {
                ok_reply(&manifest_bytes)
            } else if path.ends_with("/latest-rune.json.sig") {
                ok_reply(manifest_sig.as_bytes())
            } else {
                not_found_reply()
            };
            let _ = sock.write_all(&reply).await;
        }
    });

    let ctx = free_ctx(&base, &exe_path, &pub_b64, target);
    let outcome = run(&ctx).await.unwrap();
    assert_eq!(outcome, Outcome::Available { current: "1.2.1".into(), next: "1.3.0".into(), tag: "v1.3.0".into() });
    assert!(hits.load(Ordering::SeqCst) >= 1, "an unexpected redirect host must fall back to the API page walk");
    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn stable_free_manifest_probe_404_falls_back_to_api_walk() {
    let (kp, key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-free-probe-404");
    let exe_path = root.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    fs::write(&exe_path, b"old").unwrap();
    let target = current_server_target().unwrap_or("linux-x86_64-server");

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    // The redirect names v1.3.0, but that release carries no manifest: the probe 404s and the
    // API walk must rank the newest manifest-bearing stable (v1.2.9) as today.
    let (manifest_bytes, manifest_sig) = signed_manifest(&base, target, &kp, key_id, "1.2.9");
    let releases_json = serde_json::to_vec(&json!([
        stable_release("1.3.0", "2026-12-05T10:00:00Z", false),
        stable_release("1.2.9", "2026-12-03T11:00:00Z", true)
    ]))
    .unwrap();
    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let path = read_request_path(&mut sock).await;
            let reply = if path.starts_with("/repos/") {
                hits_srv.fetch_add(1, Ordering::SeqCst);
                if path.contains("/releases?per_page=100") { ok_reply(&releases_json) } else { not_found_reply() }
            } else if path == "/NeuralNomadsAI/CodeNomad/releases/latest" {
                redirect_reply("/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0")
            } else if path.starts_with("/NeuralNomadsAI/CodeNomad/releases/tag/") {
                ok_reply(b"")
            } else if path.ends_with("/v1.3.0/latest-rune.json") {
                not_found_reply()
            } else if path.ends_with("/v1.2.9/latest-rune.json") {
                ok_reply(&manifest_bytes)
            } else if path.ends_with("/v1.2.9/latest-rune.json.sig") {
                ok_reply(manifest_sig.as_bytes())
            } else {
                not_found_reply()
            };
            let _ = sock.write_all(&reply).await;
        }
    });

    let ctx = free_ctx(&base, &exe_path, &pub_b64, target);
    let outcome = run(&ctx).await.unwrap();
    assert_eq!(outcome, Outcome::Available { current: "1.2.1".into(), next: "1.2.9".into(), tag: "v1.2.9".into() });
    assert!(hits.load(Ordering::SeqCst) >= 1, "a probe miss must fall back to the API page walk");
    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn stable_free_redirect_tag_not_newer_is_up_to_date_without_api() {
    let (_kp, _key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-free-up-to-date");
    let exe_path = root.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    fs::write(&exe_path, b"old").unwrap();
    let target = current_server_target().unwrap_or("linux-x86_64-server");

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let path = read_request_path(&mut sock).await;
            let reply = if path.starts_with("/repos/") {
                hits_srv.fetch_add(1, Ordering::SeqCst);
                not_found_reply()
            } else if path == "/NeuralNomadsAI/CodeNomad/releases/latest" {
                redirect_reply("/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.1")
            } else if path.starts_with("/NeuralNomadsAI/CodeNomad/releases/tag/") {
                ok_reply(b"")
            } else if path.ends_with("/v1.2.1/latest-rune.json") {
                ok_reply(b"probe body is dropped: the manifest itself is never fetched on this path")
            } else {
                not_found_reply()
            };
            let _ = sock.write_all(&reply).await;
        }
    });

    let ctx = free_ctx(&base, &exe_path, &pub_b64, target);
    let outcome = run(&ctx).await.unwrap();
    assert_eq!(outcome, Outcome::UpToDate("1.2.1".into()));
    assert_eq!(hits.load(Ordering::SeqCst), 0, "an up-to-date install must short-circuit without api quota");
    server.abort();
    let _ = fs::remove_dir_all(&root);
}

// --- Preview|Alpha: the releases.atom walk ---

/// One preview/alpha release entry for an API fallback page or by-tag probe body.
fn dev_release(version: &str, published_at: &str, with_sig: bool) -> serde_json::Value {
    let mut assets = vec![json!({"name": "latest-rune.json"})];
    if with_sig {
        assets.push(json!({"name": "latest-rune.json.sig"}));
    }
    json!({
        "tag_name": format!("v{version}"),
        "draft": false,
        "prerelease": true,
        "published_at": published_at,
        "assets": assets,
    })
}

/// One `<entry>` of a releases.atom fixture: tag link + updated stamp. The `content` element
/// mirrors GitHub's real entries; the host/upgrade parser must not need it (release notes are
/// never surfaced here).
fn atom_entry(tag: &str, updated: &str) -> String {
    format!(
        "<entry><id>tag:github.com,2008:RepositoryRelease/NeuralNomadsAI/CodeNomad/{tag}</id>\
         <updated>{updated}</updated>\
         <link rel=\"self\" href=\"https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/{tag}\"/>\
         <link rel=\"alternate\" href=\"https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/{tag}\"/>\
         <title>{tag}</title><content type=\"html\">notes</content></entry>"
    )
}

/// A minimal but well-shaped releases.atom document, entries newest-first.
fn atom_feed(entries: &[String]) -> Vec<u8> {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
         <feed xmlns=\"http://www.w3.org/2005/Atom\" xml:lang=\"en-US\">\
         <id>tag:github.com,2008:https://github.com/NeuralNomadsAI/CodeNomad/releases</id>\
         <link rel=\"self\" href=\"https://github.com/NeuralNomadsAI/CodeNomad/releases.atom\"/>\
         <title>Release notes</title><updated>2026-12-18T00:00:00Z</updated>{}</feed>",
        entries.join("")
    )
    .into_bytes()
}

#[tokio::test]
async fn preview_check_uses_atom_walk_with_zero_api_requests() {
    let (kp, key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-free-atom-preview");
    let exe_path = root.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    fs::write(&exe_path, b"old").unwrap();
    let target = current_server_target().unwrap_or("linux-x86_64-server");

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let (manifest_bytes, manifest_sig) = signed_manifest(&base, target, &kp, key_id, "1.3.0-dev-20261217-aaaaaaaa");
    let atom = atom_feed(&[
        atom_entry("v1.3.0-dev-20261217-aaaaaaaa", "2026-12-17T09:00:00Z"),
        atom_entry("v1.2.1-dev-20261201-aaaa1111", "2026-12-01T09:00:00Z"),
    ]);
    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let path = read_request_path(&mut sock).await;
            let reply = if path.starts_with("/repos/") {
                hits_srv.fetch_add(1, Ordering::SeqCst);
                not_found_reply()
            } else if path == "/NeuralNomadsAI/CodeNomad/releases.atom" {
                ok_reply(&atom)
            } else if path
                == "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261217-aaaaaaaa/latest-rune.json"
            {
                ok_reply(&manifest_bytes)
            } else if path
                == "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261217-aaaaaaaa/latest-rune.json.sig"
            {
                ok_reply(manifest_sig.as_bytes())
            } else {
                not_found_reply()
            };
            let _ = sock.write_all(&reply).await;
        }
    });

    let mut ctx = free_ctx(&base, &exe_path, &pub_b64, target);
    ctx.current_version = "1.2.1-dev-20261201-aaaa1111".into();
    ctx.feed = Feed::Preview;
    let outcome = run(&ctx).await.unwrap();
    assert_eq!(
        outcome,
        Outcome::Available {
            current: "1.2.1-dev-20261201-aaaa1111".into(),
            next: "1.3.0-dev-20261217-aaaaaaaa".into(),
            tag: "v1.3.0-dev-20261217-aaaaaaaa".into()
        }
    );
    assert_eq!(hits.load(Ordering::SeqCst), 0, "preview check must not spend any api.github.com request");
    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn atom_walk_skips_alpha_on_preview_and_requires_manifest_probe() {
    let (kp, key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-free-atom-walk");
    let exe_path = root.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    fs::write(&exe_path, b"old").unwrap();
    let target = current_server_target().unwrap_or("linux-x86_64-server");

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let (manifest_bytes, manifest_sig) = signed_manifest(&base, target, &kp, key_id, "1.3.0-dev-20261205-aaaaaaaa");
    let atom = atom_feed(&[
        atom_entry("v1.4.0-alpha-20261218-cccc3333", "2026-12-18T09:00:00Z"),
        atom_entry("v1.3.1-dev-20261210-bbbb2222", "2026-12-10T09:00:00Z"),
        atom_entry("v1.3.0-dev-20261205-aaaaaaaa", "2026-12-05T09:00:00Z"),
        atom_entry("v1.2.1-dev-20261201-aaaa1111", "2026-12-01T09:00:00Z"),
    ]);
    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let path = read_request_path(&mut sock).await;
            let reply = if path.starts_with("/repos/") {
                hits_srv.fetch_add(1, Ordering::SeqCst);
                not_found_reply()
            } else if path == "/NeuralNomadsAI/CodeNomad/releases.atom" {
                ok_reply(&atom)
            } else if path
                == "/NeuralNomadsAI/CodeNomad/releases/download/v1.4.0-alpha-20261218-cccc3333/latest-rune.json"
            {
                // Negative control: the walk must never probe an alpha tag on preview. A
                // probe here would make the alpha entry the candidate and fail the outcome.
                ok_reply(b"alpha manifest must never be probed on preview")
            } else if path
                == "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.1-dev-20261210-bbbb2222/latest-rune.json"
            {
                not_found_reply()
            } else if path
                == "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261205-aaaaaaaa/latest-rune.json"
            {
                ok_reply(&manifest_bytes)
            } else if path
                == "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261205-aaaaaaaa/latest-rune.json.sig"
            {
                ok_reply(manifest_sig.as_bytes())
            } else {
                not_found_reply()
            };
            let _ = sock.write_all(&reply).await;
        }
    });

    let mut ctx = free_ctx(&base, &exe_path, &pub_b64, target);
    ctx.current_version = "1.2.1-dev-20261201-aaaa1111".into();
    ctx.feed = Feed::Preview;
    let outcome = run(&ctx).await.unwrap();
    assert_eq!(
        outcome,
        Outcome::Available {
            current: "1.2.1-dev-20261201-aaaa1111".into(),
            next: "1.3.0-dev-20261205-aaaaaaaa".into(),
            tag: "v1.3.0-dev-20261205-aaaaaaaa".into()
        }
    );
    assert_eq!(hits.load(Ordering::SeqCst), 0, "the atom walk with an in-window baseline must not spend api quota");
    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn atom_feed_without_channel_match_falls_back_to_api() {
    let (kp, key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-free-atom-fallback");
    let exe_path = root.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    fs::write(&exe_path, b"old").unwrap();
    let target = current_server_target().unwrap_or("linux-x86_64-server");

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let (manifest_bytes, manifest_sig) = signed_manifest(&base, target, &kp, key_id, "1.3.0-dev-20261217-aaaaaaaa");
    let atom = atom_feed(&[atom_entry("v2.0.0", "2026-12-17T09:00:00Z"), atom_entry("v1.9.0", "2026-12-10T09:00:00Z")]);
    let releases_json = serde_json::to_vec(&json!([
        dev_release("1.2.1-dev-20261201-aaaa1111", "2026-12-01T09:00:00Z", false),
        dev_release("1.3.0-dev-20261217-aaaaaaaa", "2026-12-17T09:00:00Z", true),
    ]))
    .unwrap();
    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let path = read_request_path(&mut sock).await;
            let reply = if path.starts_with("/repos/") {
                hits_srv.fetch_add(1, Ordering::SeqCst);
                if path.contains("/releases?per_page=100") { ok_reply(&releases_json) } else { not_found_reply() }
            } else if path == "/NeuralNomadsAI/CodeNomad/releases.atom" {
                ok_reply(&atom)
            } else if path
                == "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261217-aaaaaaaa/latest-rune.json"
            {
                ok_reply(&manifest_bytes)
            } else if path
                == "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261217-aaaaaaaa/latest-rune.json.sig"
            {
                ok_reply(manifest_sig.as_bytes())
            } else {
                // The atom's stable entries probe 404 here: no preview channel match, so the
                // walk misses and the API page walk must decide.
                not_found_reply()
            };
            let _ = sock.write_all(&reply).await;
        }
    });

    let mut ctx = free_ctx(&base, &exe_path, &pub_b64, target);
    ctx.current_version = "1.2.1-dev-20261201-aaaa1111".into();
    ctx.feed = Feed::Preview;
    let outcome = run(&ctx).await.unwrap();
    assert_eq!(
        outcome,
        Outcome::Available {
            current: "1.2.1-dev-20261201-aaaa1111".into(),
            next: "1.3.0-dev-20261217-aaaaaaaa".into(),
            tag: "v1.3.0-dev-20261217-aaaaaaaa".into()
        }
    );
    assert!(hits.load(Ordering::SeqCst) >= 1, "an atom feed without a channel match must fall back to the API walk");
    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn atom_window_missing_installed_tag_uses_api_by_tag_probe() {
    let (kp, key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-free-atom-by-tag");
    let exe_path = root.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    fs::write(&exe_path, b"old").unwrap();
    let target = current_server_target().unwrap_or("linux-x86_64-server");

    // Flavor 1: the window lacks the installed tag; the by-tag API probe supplies the older
    // published_at and the timestamp baseline decides Available.
    {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = hits.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (manifest_bytes, manifest_sig) = signed_manifest(&base, target, &kp, key_id, "1.3.0-dev-20261217-aaaaaaaa");
        let atom = atom_feed(&[atom_entry("v1.3.0-dev-20261217-aaaaaaaa", "2026-12-17T09:00:00Z")]);
        let installed_json =
            serde_json::to_vec(&dev_release("1.2.1-dev-20261201-aaaa1111", "2026-12-01T09:00:00Z", true)).unwrap();
        let server = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let path = read_request_path(&mut sock).await;
                let reply = if path.starts_with("/repos/") {
                    hits_srv.fetch_add(1, Ordering::SeqCst);
                    if path.contains("/releases/tags/v1.2.1-dev-20261201-aaaa1111") {
                        ok_reply(&installed_json)
                    } else {
                        not_found_reply()
                    }
                } else if path == "/NeuralNomadsAI/CodeNomad/releases.atom" {
                    ok_reply(&atom)
                } else if path
                    == "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261217-aaaaaaaa/latest-rune.json"
                {
                    ok_reply(&manifest_bytes)
                } else if path
                    == "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261217-aaaaaaaa/latest-rune.json.sig"
                {
                    ok_reply(manifest_sig.as_bytes())
                } else {
                    not_found_reply()
                };
                let _ = sock.write_all(&reply).await;
            }
        });
        let mut ctx = free_ctx(&base, &exe_path, &pub_b64, target);
        ctx.current_version = "1.2.1-dev-20261201-aaaa1111".into();
        ctx.feed = Feed::Preview;
        let outcome = run(&ctx).await.unwrap();
        assert_eq!(
            outcome,
            Outcome::Available {
                current: "1.2.1-dev-20261201-aaaa1111".into(),
                next: "1.3.0-dev-20261217-aaaaaaaa".into(),
                tag: "v1.3.0-dev-20261217-aaaaaaaa".into()
            }
        );
        assert!(hits.load(Ordering::SeqCst) >= 1, "an installed tag outside the window must be probed by tag");
        server.abort();
    }

    // Flavor 2: the by-tag probe 404s, so no baseline exists at all and the unchanged SemVer
    // comparison decides Available for the strictly newer candidate.
    {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = hits.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (manifest_bytes, manifest_sig) = signed_manifest(&base, target, &kp, key_id, "1.3.0-dev-20261217-aaaaaaaa");
        let atom = atom_feed(&[atom_entry("v1.3.0-dev-20261217-aaaaaaaa", "2026-12-17T09:00:00Z")]);
        let server = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let path = read_request_path(&mut sock).await;
                let reply = if path.starts_with("/repos/") {
                    hits_srv.fetch_add(1, Ordering::SeqCst);
                    not_found_reply()
                } else if path == "/NeuralNomadsAI/CodeNomad/releases.atom" {
                    ok_reply(&atom)
                } else if path
                    == "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261217-aaaaaaaa/latest-rune.json"
                {
                    ok_reply(&manifest_bytes)
                } else if path
                    == "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261217-aaaaaaaa/latest-rune.json.sig"
                {
                    ok_reply(manifest_sig.as_bytes())
                } else {
                    not_found_reply()
                };
                let _ = sock.write_all(&reply).await;
            }
        });
        let mut ctx = free_ctx(&base, &exe_path, &pub_b64, target);
        ctx.current_version = "1.2.1-dev-20261201-aaaa1111".into();
        ctx.feed = Feed::Preview;
        let outcome = run(&ctx).await.unwrap();
        assert_eq!(
            outcome,
            Outcome::Available {
                current: "1.2.1-dev-20261201-aaaa1111".into(),
                next: "1.3.0-dev-20261217-aaaaaaaa".into(),
                tag: "v1.3.0-dev-20261217-aaaaaaaa".into()
            }
        );
        assert!(hits.load(Ordering::SeqCst) >= 1, "a 404 by-tag probe must leave the SemVer fallback in charge");
        server.abort();
    }

    // Flavor 3: the candidate equals the running version — UpToDate, and the in-window
    // installed entry short-circuits the by-tag probe entirely.
    {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = hits.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let atom = atom_feed(&[atom_entry("v1.2.1-dev-20261201-aaaa1111", "2026-12-17T09:00:00Z")]);
        let server = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let path = read_request_path(&mut sock).await;
                let reply = if path.starts_with("/repos/") {
                    hits_srv.fetch_add(1, Ordering::SeqCst);
                    not_found_reply()
                } else if path == "/NeuralNomadsAI/CodeNomad/releases.atom" {
                    ok_reply(&atom)
                } else if path
                    == "/NeuralNomadsAI/CodeNomad/releases/download/v1.2.1-dev-20261201-aaaa1111/latest-rune.json"
                {
                    ok_reply(b"probe body is dropped: the manifest itself is never fetched on this path")
                } else {
                    not_found_reply()
                };
                let _ = sock.write_all(&reply).await;
            }
        });
        let mut ctx = free_ctx(&base, &exe_path, &pub_b64, target);
        ctx.current_version = "1.2.1-dev-20261201-aaaa1111".into();
        ctx.feed = Feed::Preview;
        let outcome = run(&ctx).await.unwrap();
        assert_eq!(outcome, Outcome::UpToDate("1.2.1-dev-20261201-aaaa1111".into()));
        assert_eq!(hits.load(Ordering::SeqCst), 0, "an in-window installed entry must spare the by-tag api probe");
        server.abort();
    }

    let _ = fs::remove_dir_all(&root);
}

// --- Task-2 review coverage: stable-arm branches (regression guards; they pass before and
// --- after the atom arm lands, pinning the Miss paths they document). ---

#[tokio::test]
async fn stable_free_non_stable_redirect_tag_falls_back_to_api_walk() {
    let (kp, key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-free-dev-redirect");
    let exe_path = root.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    fs::write(&exe_path, b"old").unwrap();
    let target = current_server_target().unwrap_or("linux-x86_64-server");

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let (manifest_bytes, manifest_sig) = signed_manifest(&base, target, &kp, key_id, "1.3.0");
    let releases_json = serde_json::to_vec(&json!([stable_release("1.3.0", "2026-12-03T11:00:00Z", true)])).unwrap();
    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let path = read_request_path(&mut sock).await;
            let reply = if path.starts_with("/repos/") {
                hits_srv.fetch_add(1, Ordering::SeqCst);
                if path.contains("/releases?per_page=100") { ok_reply(&releases_json) } else { not_found_reply() }
            } else if path == "/NeuralNomadsAI/CodeNomad/releases/latest" {
                redirect_reply("/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0-dev-20261217-aaaaaaaa")
            } else if path.ends_with("/v1.3.0/latest-rune.json") {
                ok_reply(&manifest_bytes)
            } else if path.ends_with("/v1.3.0/latest-rune.json.sig") {
                ok_reply(manifest_sig.as_bytes())
            } else {
                not_found_reply()
            };
            let _ = sock.write_all(&reply).await;
        }
    });

    let ctx = free_ctx(&base, &exe_path, &pub_b64, target);
    let outcome = run(&ctx).await.unwrap();
    assert_eq!(outcome, Outcome::Available { current: "1.2.1".into(), next: "1.3.0".into(), tag: "v1.3.0".into() });
    assert!(hits.load(Ordering::SeqCst) >= 1, "a non-stable redirect tag must fall back to the API page walk");
    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn stable_free_strictly_older_redirect_tag_is_up_to_date_without_api() {
    let (_kp, _key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-free-older-redirect");
    let exe_path = root.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    fs::write(&exe_path, b"old").unwrap();
    let target = current_server_target().unwrap_or("linux-x86_64-server");

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let path = read_request_path(&mut sock).await;
            let reply = if path.starts_with("/repos/") {
                hits_srv.fetch_add(1, Ordering::SeqCst);
                not_found_reply()
            } else if path == "/NeuralNomadsAI/CodeNomad/releases/latest" {
                redirect_reply("/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.0")
            } else if path.starts_with("/NeuralNomadsAI/CodeNomad/releases/tag/") {
                // The redirect landing must answer 2xx for the tag to count at all.
                ok_reply(b"")
            } else if path.ends_with("/v1.2.0/latest-rune.json") {
                ok_reply(b"probe body is dropped: the manifest itself is never fetched on this path")
            } else {
                not_found_reply()
            };
            let _ = sock.write_all(&reply).await;
        }
    });

    let ctx = free_ctx(&base, &exe_path, &pub_b64, target);
    let outcome = run(&ctx).await.unwrap();
    assert_eq!(outcome, Outcome::UpToDate("1.2.1".into()));
    assert_eq!(hits.load(Ordering::SeqCst), 0, "a strictly older redirect tag must decide without api quota");
    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn stable_free_invalid_installed_version_errors() {
    let (_kp, _key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-free-bad-version");
    let exe_path = root.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    fs::write(&exe_path, b"old").unwrap();
    let target = current_server_target().unwrap_or("linux-x86_64-server");

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let path = read_request_path(&mut sock).await;
            let reply = if path.starts_with("/repos/") {
                hits_srv.fetch_add(1, Ordering::SeqCst);
                not_found_reply()
            } else if path == "/NeuralNomadsAI/CodeNomad/releases/latest" {
                redirect_reply("/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0")
            } else if path.starts_with("/NeuralNomadsAI/CodeNomad/releases/tag/") {
                // The redirect landing must answer 2xx for the tag to count at all.
                ok_reply(b"")
            } else if path.ends_with("/v1.3.0/latest-rune.json") {
                ok_reply(b"probe body is dropped: the installed version fails to parse first")
            } else {
                not_found_reply()
            };
            let _ = sock.write_all(&reply).await;
        }
    });

    let mut ctx = free_ctx(&base, &exe_path, &pub_b64, target);
    ctx.current_version = "not-a-version".into();
    let outcome = run(&ctx).await;
    assert_eq!(outcome, Err("invalid installed version 'not-a-version'".into()));
    assert_eq!(hits.load(Ordering::SeqCst), 0, "the unusable-version error must surface without api quota");
    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn alpha_check_uses_atom_walk_with_zero_api_requests() {
    let (kp, key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-free-atom-alpha");
    let exe_path = root.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    fs::write(&exe_path, b"old").unwrap();
    let target = current_server_target().unwrap_or("linux-x86_64-server");

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let (manifest_bytes, manifest_sig) = signed_manifest(&base, target, &kp, key_id, "1.4.0-alpha-20261218-cccc3333");
    let atom = atom_feed(&[
        atom_entry("v1.4.0-alpha-20261218-cccc3333", "2026-12-18T09:00:00Z"),
        atom_entry("v1.3.0-alpha-20261201-aaaa1111", "2026-12-01T09:00:00Z"),
    ]);
    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let path = read_request_path(&mut sock).await;
            let reply = if path.starts_with("/repos/") {
                hits_srv.fetch_add(1, Ordering::SeqCst);
                not_found_reply()
            } else if path == "/NeuralNomadsAI/CodeNomad/releases.atom" {
                ok_reply(&atom)
            } else if path
                == "/NeuralNomadsAI/CodeNomad/releases/download/v1.4.0-alpha-20261218-cccc3333/latest-rune.json"
            {
                ok_reply(&manifest_bytes)
            } else if path
                == "/NeuralNomadsAI/CodeNomad/releases/download/v1.4.0-alpha-20261218-cccc3333/latest-rune.json.sig"
            {
                ok_reply(manifest_sig.as_bytes())
            } else {
                not_found_reply()
            };
            let _ = sock.write_all(&reply).await;
        }
    });

    let mut ctx = free_ctx(&base, &exe_path, &pub_b64, target);
    ctx.current_version = "1.3.0-alpha-20261201-aaaa1111".into();
    ctx.feed = Feed::Alpha;
    let outcome = run(&ctx).await.unwrap();
    assert_eq!(
        outcome,
        Outcome::Available {
            current: "1.3.0-alpha-20261201-aaaa1111".into(),
            next: "1.4.0-alpha-20261218-cccc3333".into(),
            tag: "v1.4.0-alpha-20261218-cccc3333".into()
        }
    );
    assert_eq!(hits.load(Ordering::SeqCst), 0, "alpha check must not spend any api.github.com request");
    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn stable_free_redirect_landing_non_2xx_falls_back_to_api_walk() {
    let (kp, key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-free-landing-404");
    let exe_path = root.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    fs::write(&exe_path, b"old").unwrap();
    let target = current_server_target().unwrap_or("linux-x86_64-server");

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let (manifest_bytes, manifest_sig) = signed_manifest(&base, target, &kp, key_id, "1.3.0");
    let releases_json = serde_json::to_vec(&json!([stable_release("1.3.0", "2026-12-03T11:00:00Z", true)])).unwrap();
    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let path = read_request_path(&mut sock).await;
            let reply = if path.starts_with("/repos/") {
                hits_srv.fetch_add(1, Ordering::SeqCst);
                if path.contains("/releases?per_page=100") { ok_reply(&releases_json) } else { not_found_reply() }
            } else if path == "/NeuralNomadsAI/CodeNomad/releases/latest" {
                redirect_reply("/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0")
            } else if path.ends_with("/v1.3.0/latest-rune.json") {
                ok_reply(&manifest_bytes)
            } else if path.ends_with("/v1.3.0/latest-rune.json.sig") {
                ok_reply(manifest_sig.as_bytes())
            } else {
                // The tag-page landing answers 404: an error-page landing is no tag, so the
                // manifest routes above must never be probed and the API walk must decide.
                not_found_reply()
            };
            let _ = sock.write_all(&reply).await;
        }
    });

    let ctx = free_ctx(&base, &exe_path, &pub_b64, target);
    let outcome = run(&ctx).await.unwrap();
    assert_eq!(outcome, Outcome::Available { current: "1.2.1".into(), next: "1.3.0".into(), tag: "v1.3.0".into() });
    assert!(hits.load(Ordering::SeqCst) >= 1, "a non-2xx redirect landing must fall back to the API page walk");
    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn atom_installed_entry_without_manifest_probe_leaves_semver_in_charge() {
    let (kp, key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-free-atom-no-installed-manifest");
    let exe_path = root.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    fs::write(&exe_path, b"old").unwrap();
    let target = current_server_target().unwrap_or("linux-x86_64-server");

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    // The installed tag is in the feed window but its manifest probe 404s: the in-window
    // record claims no manifest asset, so the timestamp gate has no baseline and the SemVer
    // gate admits the (semver-newer, timestamp-older) candidate.
    let (manifest_bytes, manifest_sig) = signed_manifest(&base, target, &kp, key_id, "1.3.0-dev-20261205-aaaaaaaa");
    let atom = atom_feed(&[
        atom_entry("v1.3.0-dev-20261205-aaaaaaaa", "2026-12-05T09:00:00Z"),
        atom_entry("v1.2.1-dev-20261201-aaaa1111", "2026-12-10T09:00:00Z"),
    ]);
    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let path = read_request_path(&mut sock).await;
            let reply = if path.starts_with("/repos/") {
                hits_srv.fetch_add(1, Ordering::SeqCst);
                not_found_reply()
            } else if path == "/NeuralNomadsAI/CodeNomad/releases.atom" {
                ok_reply(&atom)
            } else if path
                == "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261205-aaaaaaaa/latest-rune.json"
            {
                ok_reply(&manifest_bytes)
            } else if path
                == "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261205-aaaaaaaa/latest-rune.json.sig"
            {
                ok_reply(manifest_sig.as_bytes())
            } else {
                not_found_reply()
            };
            let _ = sock.write_all(&reply).await;
        }
    });

    let mut ctx = free_ctx(&base, &exe_path, &pub_b64, target);
    ctx.current_version = "1.2.1-dev-20261201-aaaa1111".into();
    ctx.feed = Feed::Preview;
    let outcome = run(&ctx).await.unwrap();
    assert_eq!(
        outcome,
        Outcome::Available {
            current: "1.2.1-dev-20261201-aaaa1111".into(),
            next: "1.3.0-dev-20261205-aaaaaaaa".into(),
            tag: "v1.3.0-dev-20261205-aaaaaaaa".into()
        }
    );
    assert_eq!(hits.load(Ordering::SeqCst), 0, "the manifest-less in-window record stays free-path");
    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn atom_installed_entry_with_lost_timestamp_uses_by_tag_probe() {
    let (kp, key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-free-atom-lost-stamp");
    let exe_path = root.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    fs::write(&exe_path, b"old").unwrap();
    let target = current_server_target().unwrap_or("linux-x86_64-server");

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    // The in-window installed entry has no usable <updated>: it cannot be the baseline, so
    // the by-tag API probe decides — and its NEWER timestamp makes the build up to date.
    let (manifest_bytes, manifest_sig) = signed_manifest(&base, target, &kp, key_id, "1.3.0-dev-20261217-aaaaaaaa");
    let atom = atom_feed(&[
        atom_entry("v1.3.0-dev-20261217-aaaaaaaa", "2026-12-17T09:00:00Z"),
        atom_entry("v1.2.1-dev-20261201-aaaa1111", "not-a-timestamp"),
    ]);
    let installed_json =
        serde_json::to_vec(&dev_release("1.2.1-dev-20261201-aaaa1111", "2026-12-18T09:00:00Z", true)).unwrap();
    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let path = read_request_path(&mut sock).await;
            let reply = if path.starts_with("/repos/") {
                hits_srv.fetch_add(1, Ordering::SeqCst);
                if path.contains("/releases/tags/v1.2.1-dev-20261201-aaaa1111") {
                    ok_reply(&installed_json)
                } else {
                    not_found_reply()
                }
            } else if path == "/NeuralNomadsAI/CodeNomad/releases.atom" {
                ok_reply(&atom)
            } else if path
                == "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261217-aaaaaaaa/latest-rune.json"
            {
                ok_reply(&manifest_bytes)
            } else if path
                == "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261217-aaaaaaaa/latest-rune.json.sig"
            {
                ok_reply(manifest_sig.as_bytes())
            } else {
                not_found_reply()
            };
            let _ = sock.write_all(&reply).await;
        }
    });

    let mut ctx = free_ctx(&base, &exe_path, &pub_b64, target);
    ctx.current_version = "1.2.1-dev-20261201-aaaa1111".into();
    ctx.feed = Feed::Preview;
    let outcome = run(&ctx).await.unwrap();
    assert_eq!(outcome, Outcome::UpToDate("1.2.1-dev-20261201-aaaa1111".into()));
    assert!(hits.load(Ordering::SeqCst) >= 1, "the unusable in-window stamp must hand the baseline to the by-tag probe");
    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn atom_candidate_with_unparseable_version_falls_back_to_api_walk() {
    let (kp, key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-free-atom-bad-version");
    let exe_path = root.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    fs::write(&exe_path, b"old").unwrap();
    let target = current_server_target().unwrap_or("linux-x86_64-server");

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    // The walked candidate's tag carries an unparseable version ("1.3.0.5"): the free path
    // must treat it as a Miss, never a propagated "invalid candidate release version" error.
    let (manifest_bytes, manifest_sig) = signed_manifest(&base, target, &kp, key_id, "1.3.0-dev-20261217-aaaaaaaa");
    let atom = atom_feed(&[atom_entry("v1.3.0.5", "2026-12-17T09:00:00Z")]);
    let releases_json = serde_json::to_vec(&json!([
        dev_release("1.2.1-dev-20261201-aaaa1111", "2026-12-01T09:00:00Z", false),
        dev_release("1.3.0-dev-20261217-aaaaaaaa", "2026-12-17T09:00:00Z", true),
    ]))
    .unwrap();
    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let path = read_request_path(&mut sock).await;
            let reply = if path.starts_with("/repos/") {
                hits_srv.fetch_add(1, Ordering::SeqCst);
                if path.contains("/releases?per_page=100") { ok_reply(&releases_json) } else { not_found_reply() }
            } else if path == "/NeuralNomadsAI/CodeNomad/releases.atom" {
                ok_reply(&atom)
            } else if path == "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0.5/latest-rune.json" {
                ok_reply(b"probe body is dropped")
            } else if path
                == "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261217-aaaaaaaa/latest-rune.json"
            {
                ok_reply(&manifest_bytes)
            } else if path
                == "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261217-aaaaaaaa/latest-rune.json.sig"
            {
                ok_reply(manifest_sig.as_bytes())
            } else {
                not_found_reply()
            };
            let _ = sock.write_all(&reply).await;
        }
    });

    let mut ctx = free_ctx(&base, &exe_path, &pub_b64, target);
    ctx.current_version = "1.2.1-dev-20261201-aaaa1111".into();
    ctx.feed = Feed::Preview;
    let outcome = run(&ctx).await.unwrap();
    assert_eq!(
        outcome,
        Outcome::Available {
            current: "1.2.1-dev-20261201-aaaa1111".into(),
            next: "1.3.0-dev-20261217-aaaaaaaa".into(),
            tag: "v1.3.0-dev-20261217-aaaaaaaa".into()
        }
    );
    assert!(hits.load(Ordering::SeqCst) >= 1, "the unparseable candidate version must fall back to the API walk");
    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn tag_prerelease_is_fail_closed_on_unusable_versions() {
    assert!(!free::tag_prerelease("v1.3.0"));
    assert!(free::tag_prerelease("v1.3.0-dev-20261217-aaaaaaaa"));
    // A version that fails Version::parse counts as a prerelease (fail-closed), like the
    // updater's atom arm — not as a stable-shaped tag.
    assert!(free::tag_prerelease("v1.3.0.5"));
    // An unversioned tag counts as a prerelease.
    assert!(free::tag_prerelease("release-foo"));
}
