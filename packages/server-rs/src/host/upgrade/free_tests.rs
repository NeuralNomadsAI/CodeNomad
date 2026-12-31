//! Free-path discovery tests for the self-updater's free sources. The raw-TCP loopback
//! fixtures serve github.com's free endpoints (`releases/latest` redirect, `releases.atom`,
//! release-asset probes) and count api-shaped requests (paths under `/repos/`) for the
//! zero-quota assertions. The `releases.atom` walk tests live in `free_atom_tests.rs`.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use ring::signature::Ed25519KeyPair;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::tests::{sign_test_bytes, test_keypair};
use super::*;

pub(super) fn ok_reply(body: &[u8]) -> Vec<u8> {
    let mut reply =
        format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len()).into_bytes();
    reply.extend_from_slice(body);
    reply
}

pub(super) fn not_found_reply() -> Vec<u8> {
    b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_vec()
}

fn redirect_reply(location: &str) -> Vec<u8> {
    format!("HTTP/1.1 302 Found\r\nlocation: {location}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").into_bytes()
}

/// A signed stable manifest (+ detached signature) for `version`, with a real archive URL,
/// sha256, and signatures so run()'s verify tail accepts it; check-only never downloads
/// the archive itself.
pub(super) fn signed_manifest(
    base: &str,
    target: &str,
    kp: &Ed25519KeyPair,
    key_id: [u8; 8],
    version: &str,
) -> (Vec<u8>, String) {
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

pub(super) fn free_ctx(base: &str, exe_path: &std::path::Path, pub_b64: &str, target: &str) -> Context {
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

pub(super) async fn read_request_path(sock: &mut tokio::net::TcpStream) -> String {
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
async fn stable_free_redirect_gates_preview_by_last_modified() {
    let (kp, key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-free-preview-gate");
    fs::create_dir_all(&root).unwrap();
    let exe_path = root.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    fs::write(&exe_path, b"old").unwrap();
    let target = current_server_target().unwrap_or("linux-x86_64-server");

    for (current, last_modified, expect_offer, expect_api) in [
        ("2.1.2-dev-20261230-114307-6c49e3dc", Some("Sat, 26 Dec 2026 14:00:53 GMT"), false, false),
        ("2.1.2-dev-20261225-000000-6c49e3dc", Some("Sat, 26 Dec 2026 14:00:53 GMT"), true, false),
        ("2.1.2-dev-20261225-000000-6c49e3dc", None, true, true),
        ("2.1.2-dev-20261230-114307-6c49e3dc", None, false, true),
    ] {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = hits.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (manifest_bytes, manifest_sig) = signed_manifest(&base, target, &kp, key_id, "2.1.2");
        let releases_json =
            serde_json::to_vec(&json!([stable_release("2.1.2", "2026-12-26T14:01:25Z", true)])).unwrap();
        let server = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let path = read_request_path(&mut sock).await;
                let reply = if path.starts_with("/repos/") {
                    hits_srv.fetch_add(1, Ordering::SeqCst);
                    if path.contains("/releases?per_page=100") { ok_reply(&releases_json) } else { not_found_reply() }
                } else if path == "/NeuralNomadsAI/CodeNomad/releases/latest" {
                    redirect_reply("/NeuralNomadsAI/CodeNomad/releases/tag/v2.1.2")
                } else if path.starts_with("/NeuralNomadsAI/CodeNomad/releases/tag/") {
                    ok_reply(b"")
                } else if path.ends_with("/v2.1.2/latest-rune.json") {
                    match last_modified {
                        Some(lm) => {
                            let mut reply = format!(
                                "HTTP/1.1 200 OK\r\nlast-modified: {lm}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                                manifest_bytes.len()
                            )
                            .into_bytes();
                            reply.extend_from_slice(&manifest_bytes);
                            reply
                        }
                        None => ok_reply(&manifest_bytes),
                    }
                } else if path.ends_with("/v2.1.2/latest-rune.json.sig") {
                    ok_reply(manifest_sig.as_bytes())
                } else {
                    not_found_reply()
                };
                let _ = sock.write_all(&reply).await;
            }
        });
        let mut ctx = free_ctx(&base, &exe_path, &pub_b64, target);
        ctx.current_version = current.into();
        let outcome = run(&ctx).await.unwrap();
        server.abort();
        if expect_offer {
            assert_eq!(
                outcome,
                Outcome::Available { current: current.into(), next: "2.1.2".into(), tag: "v2.1.2".into() }
            );
        } else {
            assert_eq!(outcome, Outcome::UpToDate(current.into()));
        }
        assert_eq!(hits.load(Ordering::SeqCst) > 0, expect_api, "{current} / {last_modified:?}");
    }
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
