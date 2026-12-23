use super::free::select_candidate;
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use flate2::{Compression, write::GzEncoder};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::json;
use std::io::Write;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub(super) fn test_keypair() -> (Ed25519KeyPair, [u8; 8], String) {
    let seed = [0x42u8; 32];
    let kp = Ed25519KeyPair::from_seed_unchecked(&seed).unwrap();
    let key_id = [1, 2, 3, 4, 5, 6, 7, 8];
    let mut packet = Vec::with_capacity(42);
    packet.extend_from_slice(b"Ed");
    packet.extend_from_slice(&key_id);
    packet.extend_from_slice(kp.public_key().as_ref());
    let pub_text = format!("untrusted comment: test key\n{}\n", BASE64.encode(&packet));
    (kp, key_id, BASE64.encode(pub_text.as_bytes()))
}

pub(super) fn sign_test_bytes(kp: &Ed25519KeyPair, key_id: [u8; 8], bytes: &[u8], file: &str, version: &str) -> String {
    let mut hasher = minisign::Blake2b512::new();
    hasher.update(bytes);
    let prehash = hasher.finalize();
    let data_sig = kp.sign(&prehash);
    let trusted_comment = format!("timestamp:1700000000\tfile:{file}\tversion:{version}\tprehashed");
    let mut global_msg = Vec::new();
    global_msg.extend_from_slice(data_sig.as_ref());
    global_msg.extend_from_slice(trusted_comment.as_bytes());
    let global_sig = kp.sign(&global_msg);
    let mut packet = Vec::with_capacity(74);
    packet.extend_from_slice(b"ED");
    packet.extend_from_slice(&key_id);
    packet.extend_from_slice(data_sig.as_ref());
    let sig_text = format!(
        "untrusted comment: test sig\n{}\ntrusted comment: {trusted_comment}\n{}\n",
        BASE64.encode(&packet),
        BASE64.encode(global_sig.as_ref()),
    );
    BASE64.encode(sig_text.as_bytes())
}

fn make_tar_gz(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut tar = Vec::new();
    for (name, data) in entries {
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        header[100..107].copy_from_slice(b"0000755");
        let size_oct = format!("{:011o}", data.len());
        header[124..135].copy_from_slice(size_oct.as_bytes());
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        for b in &mut header[148..156] {
            *b = b' ';
        }
        let sum: u64 = header.iter().map(|&b| b as u64).sum();
        let chk = format!("{sum:06o}\0 ");
        header[148..156].copy_from_slice(chk.as_bytes());
        tar.extend_from_slice(&header);
        tar.extend_from_slice(data);
        let pad = (512 - (data.len() % 512)) % 512;
        tar.resize(tar.len() + pad, 0);
    }
    tar.resize(tar.len() + 1024, 0);
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&tar).unwrap();
    gz.finish().unwrap()
}

fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, data) in entries {
            writer.start_file(*name, opts).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
    }
    cursor.into_inner()
}

#[test]
fn regression_install_failed_publication_restores_absent_public() {
    let dir = crate::shared::test_dir("install-rollback");
    let bin = if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" };
    let exe = dir.join(bin);
    fs::write(&exe, b"old").unwrap();
    let prior = exe.with_added_extension("old");
    fs::write(&prior, b"prior").unwrap();
    // A disconnected plugins directory occupies the destination but cannot receive a directory rename.
    let link = dir.join("plugins");
    let missing = dir.join("offline");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&missing, &link).unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let out = std::process::Command::new("cmd")
            .creation_flags(0x0800_0000)
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&link)
            .arg(&missing)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    let archive =
        make_zip(&[(bin, b"new"), ("public/index.html", b"new-ui"), ("plugins/codenomad/plugin.mjs", b"new-plugin")]);
    let result = install_staged(&exe, &archive, true);
    let binary = fs::read(&exe).unwrap();
    let residual_ui = dir.join("public").try_exists().unwrap();
    let retained = fs::read(&prior).ok();
    let link_preserved = fs::read_link(&link).is_ok();
    fs::remove_dir_all(dir).unwrap();
    assert!(result.is_err() && link_preserved, "{result:?}, original link retained: {link_preserved}");
    assert_eq!(binary, b"old");
    assert!(!residual_ui, "{result:?}: old binary restored alongside new UI");
    assert_eq!(retained.as_deref(), Some(b"prior".as_slice()));
}

#[test]
fn regression_install_rejected_archive_preserves_existing_backup() {
    let dir = crate::shared::test_dir("install-existing-backup");
    let bin = if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" };
    let exe = dir.join(bin);
    let backup = dir.join(format!("{bin}.old"));
    fs::write(&exe, b"current").unwrap();
    fs::write(&backup, b"prior").unwrap();
    let result = install_staged(&exe, &make_zip(&[(bin, b"incomplete")]), true);
    assert!(result.unwrap_err().contains("incomplete"));
    assert_eq!(fs::read(&exe).unwrap(), b"current");
    let retained = fs::read_to_string(backup).ok();
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(retained.as_deref(), Some("prior"), "rejected before publication but .old was deleted");
}

#[test]
fn regression_install_incomplete_rollback_keeps_backup_and_restores_other_paths() {
    let dir = crate::shared::test_dir("install-rollback-blocked");
    let saved = dir.join("saved");
    let live = dir.join("live");
    let public = dir.join("public");
    let staged = dir.join("staged");
    fs::write(&saved, b"original").unwrap();
    fs::write(&live, b"occupied").unwrap();
    fs::create_dir(&public).unwrap();
    let err = rollback(vec![(&public, &staged), (&saved, &live)]).unwrap_err();
    assert!(err.contains(&saved.display().to_string()));
    assert_eq!(fs::read(&saved).unwrap(), b"original");
    assert_eq!(fs::read(&live).unwrap(), b"occupied");
    assert!(!public.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn minisign_verifies_valid_and_rejects_tampered_or_wrong_version() {
    let (kp, key_id, pub_b64) = test_keypair();
    let pubkey = PublicKey::parse(&pub_b64).unwrap();
    let payload = b"standalone server archive payload";
    let sig_b64 = sign_test_bytes(&kp, key_id, payload, "server.tar.gz", "1.3.0");
    let sig = Signature::parse(&sig_b64).unwrap();
    sig.verify_bytes(&pubkey, payload, "1.3.0").unwrap();
    assert!(sig.verify_bytes(&pubkey, b"tampered", "1.3.0").is_err());
    assert!(sig.verify_bytes(&pubkey, payload, "1.3.1").is_err());
}

#[test]
fn archive_extracts_valid_tar_and_zip_and_rejects_traversal() {
    let root = crate::shared::test_dir("upgrade-archive");
    let tar_bytes = make_tar_gz(&[("codenomad-rs", b"bin"), ("public/index.html", b"<html/>")]);
    archive::extract(&tar_bytes, false, &root.join("tar")).unwrap();
    assert_eq!(fs::read(root.join("tar/codenomad-rs")).unwrap(), b"bin");
    assert_eq!(fs::read(root.join("tar/public/index.html")).unwrap(), b"<html/>");

    let zip_bytes = make_zip(&[("codenomad-rs.exe", b"exe"), ("plugins/a/plugin.mjs", b"export {}")]);
    archive::extract(&zip_bytes, true, &root.join("zip")).unwrap();
    assert_eq!(fs::read(root.join("zip/codenomad-rs.exe")).unwrap(), b"exe");
    assert_eq!(fs::read(root.join("zip/plugins/a/plugin.mjs")).unwrap(), b"export {}");

    let evil_tar = make_tar_gz(&[("../escape", b"nope")]);
    assert!(archive::extract(&evil_tar, false, &root.join("evil-tar")).is_err());
    let evil_zip = make_zip(&[("../escape", b"nope")]);
    assert!(archive::extract(&evil_zip, true, &root.join("evil-zip")).is_err());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn select_candidate_accepts_unified_v_tag_and_refuses_downgrade() {
    let releases = vec![
        ReleaseRecord {
            tag_name: "v1.3.0".into(),
            draft: false,
            prerelease: false,
            published_at: Some("2026-12-03T10:00:00Z".into()),
            assets: vec!["latest.json".into(), "latest-rune.json".into(), "latest-rune.json.sig".into()],
        },
        ReleaseRecord {
            tag_name: "v1.4.0".into(),
            draft: false,
            prerelease: false,
            published_at: Some("2026-12-04T10:00:00Z".into()),
            assets: vec!["latest.json".into()],
        },
    ];
    let picked = select_candidate(&releases, "1.2.1", Feed::Stable).unwrap().unwrap();
    assert_eq!(picked.tag_name, "v1.3.0");
    assert!(select_candidate(&releases, "1.3.0", Feed::Stable).unwrap().is_none());
    assert!(select_candidate(&releases, "1.4.0", Feed::Stable).unwrap().is_none());
    // A withdrawn preview is not listed: the older stable is not an update, a later one is.
    assert!(select_candidate(&releases, "1.3.0-dev-20261203-100001-aaaa1111", Feed::Preview).unwrap().is_none());
    assert!(select_candidate(&releases, "1.3.0-dev-20261203-095959-aaaa1111", Feed::Preview).unwrap().is_some());
}

#[tokio::test]
async fn end_to_end_loopback_upgrade_verifies_signatures_and_replaces_bundle() {
    let (kp, key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-e2e");
    let install_dir = root.join("install");
    fs::create_dir_all(install_dir.join("public")).unwrap();
    fs::create_dir_all(install_dir.join("plugins/codenomad")).unwrap();
    let bin_name = if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" };
    let exe_path = install_dir.join(bin_name);
    fs::write(&exe_path, b"old-binary").unwrap();
    #[cfg(unix)]
    fs::write(exe_path.with_added_extension("old"), b"unrelated").unwrap();
    fs::write(install_dir.join("public/index.html"), b"old-ui").unwrap();
    fs::write(install_dir.join("plugins/codenomad/plugin.mjs"), b"old-plugin").unwrap();

    let (asset_name, archive_bytes) = if cfg!(windows) {
        (
            "CodeNomad-Server-windows-x64-1.3.0.zip",
            make_zip(&[
                ("codenomad-rs.exe", b"new-binary-v1.3.0"),
                ("public/index.html", b"new-ui-v1.3.0"),
                ("plugins/codenomad/plugin.mjs", b"new-plugin-v1.3.0"),
            ]),
        )
    } else {
        (
            "CodeNomad-Server-linux-x64-1.3.0.tar.gz",
            make_tar_gz(&[
                ("codenomad-rs", b"new-binary-v1.3.0"),
                ("public/index.html", b"new-ui-v1.3.0"),
                ("plugins/codenomad/plugin.mjs", b"new-plugin-v1.3.0"),
            ]),
        )
    };
    let target = if cfg!(windows) { "windows-x86_64-server" } else { "linux-x86_64-server" };

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let asset_url = format!("{base}/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0/{asset_name}");
    let archive_sig = sign_test_bytes(&kp, key_id, &archive_bytes, asset_name, "1.3.0");
    let archive_sha = hex_sha256(&archive_bytes);
    let manifest_bytes = serde_json::to_vec(&json!({
        "version": "1.3.0",
        "platforms": {
            target: {
                "url": asset_url,
                "signature": archive_sig,
                "sha256": archive_sha,
            }
        }
    }))
    .unwrap();
    let manifest_sig = sign_test_bytes(&kp, key_id, &manifest_bytes, "latest-rune.json", "1.3.0");
    let releases_json = serde_json::to_vec(&json!([
        {
            "tag_name": "v1.3.0",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-12-03T11:00:00Z",
            "assets": [
                {"name": "latest-rune.json"},
                {"name": "latest-rune.json.sig"},
                {"name": asset_name}
            ]
        }
    ]))
    .unwrap();

    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req.split_whitespace().nth(1).unwrap_or("");
            let (status, body): (&str, &[u8]) = if path.starts_with("/repos/") && path.contains("page=1") {
                ("200 OK", &releases_json)
            } else if path.ends_with("/latest-rune.json") {
                ("200 OK", &manifest_bytes)
            } else if path.ends_with("/latest-rune.json.sig") {
                ("200 OK", manifest_sig.as_bytes())
            } else if path.ends_with(asset_name) {
                ("200 OK", &archive_bytes)
            } else {
                ("404 Not Found", b"not found")
            };
            let head = format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
            let _ = sock.write_all(head.as_bytes()).await;
            let _ = sock.write_all(body).await;
        }
    });

    let ctx = Context {
        api_base: base.clone(),
        download_base: base,
        repo: "NeuralNomadsAI/CodeNomad".into(),
        current_version: "1.2.1".into(),
        target: target.into(),
        pubkey_raw: pub_b64,
        exe_path: exe_path.clone(),
        feed: Feed::Stable,
        check_only: false,
        allow_loopback_http: true,
    };

    // Guard refuses when a desktop client binary sits beside codenomad-rs.
    fs::write(install_dir.join("codenomad-rune"), b"desktop").unwrap();
    assert!(run(&ctx).await.unwrap_err().contains("desktop installation"));
    fs::remove_file(install_dir.join("codenomad-rune")).unwrap();

    // Check-only reports availability without touching disk.
    let mut check_ctx = Context { check_only: true, ..ctx };
    let checked = run(&check_ctx).await.unwrap();
    assert_eq!(checked, Outcome::Available { current: "1.2.1".into(), next: "1.3.0".into(), tag: "v1.3.0".into() });
    assert_eq!(fs::read(&exe_path).unwrap(), b"old-binary");

    // Real upgrade swaps binary, public/, and plugins/ atomically.
    check_ctx.check_only = false;
    let upgraded = run(&check_ctx).await.unwrap();
    assert_eq!(upgraded, Outcome::Upgraded { from: "1.2.1".into(), to: "1.3.0".into(), tag: "v1.3.0".into() });
    assert_eq!(fs::read(&exe_path).unwrap(), b"new-binary-v1.3.0");
    #[cfg(unix)]
    assert_eq!(fs::read(exe_path.with_added_extension("old")).unwrap(), b"unrelated");
    assert_eq!(fs::read(install_dir.join("public/index.html")).unwrap(), b"new-ui-v1.3.0");
    assert_eq!(fs::read(install_dir.join("plugins/codenomad/plugin.mjs")).unwrap(), b"new-plugin-v1.3.0");

    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn redirect_to_credentialed_url_and_invalid_repo_are_refused() {
    let (_kp, _key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-redirect-repo");
    let exe_path = root.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    fs::create_dir_all(&root).unwrap();
    fs::write(&exe_path, b"old").unwrap();

    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let bad_location = format!("http://user:secret@127.0.0.1:{}/redirected", listener.local_addr().unwrap().port());
    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req.split_whitespace().nth(1).unwrap_or("");
            if path == "/redirected" {
                hits_srv.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let reply = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n[]";
                let _ = sock.write_all(reply.as_bytes()).await;
            } else {
                let reply = format!(
                    "HTTP/1.1 302 Found\r\nlocation: {bad_location}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                );
                let _ = sock.write_all(reply.as_bytes()).await;
            }
        }
    });

    let target = current_server_target().unwrap_or("linux-x86_64-server").to_owned();
    let redirect_ctx = Context {
        api_base: base.clone(),
        download_base: base.clone(),
        repo: "NeuralNomadsAI/CodeNomad".into(),
        current_version: "1.2.1".into(),
        target: target.clone(),
        pubkey_raw: pub_b64.clone(),
        exe_path: exe_path.clone(),
        feed: Feed::Stable,
        check_only: true,
        allow_loopback_http: true,
    };
    assert!(run(&redirect_ctx).await.is_err(), "redirect to credentialed URL must fail");
    assert_eq!(
        hits.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "client must not follow a redirect to a credentialed URL"
    );

    let bad_repo_ctx = Context {
        api_base: base.clone(),
        download_base: base,
        repo: "owner/repo/../../evil".into(),
        current_version: "1.2.1".into(),
        target,
        pubkey_raw: pub_b64,
        exe_path,
        feed: Feed::Stable,
        check_only: true,
        allow_loopback_http: true,
    };
    let err = run(&bad_repo_ctx).await.unwrap_err();
    assert!(err.contains("repository"), "invalid repo must be rejected before networking, got: {err}");

    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn stable_requires_sha256_and_alpha_uses_exact_tag_and_parsed_timestamps() {
    let (kp, key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-ordering");
    let exe_path = root.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    fs::create_dir_all(&root).unwrap();
    fs::write(&exe_path, b"old").unwrap();
    let target = current_server_target().unwrap_or("linux-x86_64-server");

    // 1. Timezone-aware timestamp ordering: 11:00Z is NEWER than 12:00+02:00 (= 10:00Z).
    let tz_releases = vec![
        ReleaseRecord {
            tag_name: "v1.2.0-dev-20261201-aaaa1111".into(),
            draft: false,
            prerelease: true,
            published_at: Some("2026-12-01T12:00:00+02:00".into()),
            assets: vec!["latest-rune.json".into()],
        },
        ReleaseRecord {
            tag_name: "v1.2.0-alpha-20261201-bbbb2222".into(),
            draft: false,
            prerelease: true,
            published_at: Some("2026-12-01T11:00:00Z".into()),
            assets: vec!["latest-rune.json".into()],
        },
    ];
    let picked = select_candidate(&tz_releases, "1.2.0-dev-20261201-aaaa1111", Feed::Alpha)
        .unwrap()
        .expect("11:00Z must be recognized as newer than 12:00+02:00 (10:00Z)");
    assert_eq!(picked.tag_name, "v1.2.0-alpha-20261201-bbbb2222");

    // 2. Installed -dev- build absent from page 1 must be resolved via exact tag lookup so a newer
    //    -alpha- build is offered (SemVer alone would wrongly rank "alpha" < "dev").
    let alpha_ver = "1.2.0-alpha-20261202-bbbb2222";
    let dev_ver = "1.2.0-dev-20261101-aaaa1111";
    let stable_ver = "1.3.0";
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let alpha_sig = sign_test_bytes(&kp, key_id, b"payload", "srv.tar.gz", alpha_ver);
    let alpha_manifest = serde_json::to_vec(&json!({
        "version": alpha_ver,
        "platforms": { target: { "url": format!("{base}/a.tar.gz"), "signature": alpha_sig } }
    }))
    .unwrap();
    let stable_sig = sign_test_bytes(&kp, key_id, b"payload", "srv.tar.gz", stable_ver);
    // Stable manifest intentionally omits sha256.
    let stable_manifest = serde_json::to_vec(&json!({
        "version": stable_ver,
        "platforms": { target: { "url": format!("{base}/s.tar.gz"), "signature": stable_sig } }
    }))
    .unwrap();
    let stable_manifest_sig = sign_test_bytes(&kp, key_id, &stable_manifest, "latest-rune.json", stable_ver);
    let releases_json = serde_json::to_vec(&json!([
        {
            "tag_name": format!("v{alpha_ver}"),
            "draft": false,
            "prerelease": true,
            "published_at": "2026-12-02T10:00:00Z",
            "assets": [{"name": "latest-rune.json"}]
        },
        {
            "tag_name": format!("v{stable_ver}"),
            "draft": false,
            "prerelease": false,
            "published_at": "2026-12-01T10:00:00Z",
            "assets": [{"name": "latest-rune.json"}, {"name": "latest-rune.json.sig"}]
        }
    ]))
    .unwrap();
    let installed_tag_json = serde_json::to_vec(&json!({
        "tag_name": format!("v{dev_ver}"),
        "draft": false,
        "prerelease": true,
        "published_at": "2026-11-01T10:00:00Z",
        "assets": []
    }))
    .unwrap();

    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req.split_whitespace().nth(1).unwrap_or("");
            let (status, body): (&str, &[u8]) = if path.contains("/releases?per_page=100&page=1") {
                ("200 OK", &releases_json)
            } else if path == format!("/repos/NeuralNomadsAI/CodeNomad/releases/tags/v{dev_ver}") {
                ("200 OK", &installed_tag_json)
            } else if path.ends_with(&format!("/v{alpha_ver}/latest-rune.json")) {
                ("200 OK", &alpha_manifest)
            } else if path.ends_with(&format!("/v{stable_ver}/latest-rune.json")) {
                ("200 OK", &stable_manifest)
            } else if path.ends_with(&format!("/v{stable_ver}/latest-rune.json.sig")) {
                ("200 OK", stable_manifest_sig.as_bytes())
            } else {
                ("404 Not Found", b"not found")
            };
            let head = format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
            let _ = sock.write_all(head.as_bytes()).await;
            let _ = sock.write_all(body).await;
        }
    });

    let alpha_ctx = Context {
        api_base: base.clone(),
        download_base: base.clone(),
        repo: "NeuralNomadsAI/CodeNomad".into(),
        current_version: dev_ver.into(),
        target: target.into(),
        pubkey_raw: pub_b64.clone(),
        exe_path: exe_path.clone(),
        feed: Feed::Alpha,
        check_only: true,
        allow_loopback_http: true,
    };
    assert_eq!(
        run(&alpha_ctx).await.unwrap(),
        Outcome::Available { current: dev_ver.into(), next: alpha_ver.into(), tag: format!("v{alpha_ver}") }
    );

    let stable_ctx = Context {
        api_base: base.clone(),
        download_base: base,
        repo: "NeuralNomadsAI/CodeNomad".into(),
        current_version: "1.2.1".into(),
        target: target.into(),
        pubkey_raw: pub_b64,
        exe_path,
        feed: Feed::Stable,
        check_only: true,
        allow_loopback_http: true,
    };
    let err = run(&stable_ctx).await.unwrap_err();
    assert!(err.contains("sha256"), "stable manifest without sha256 must be rejected, got: {err}");

    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn archive_ignores_binary_pax_xattrs_and_rejects_duplicate_entries() {
    let root = crate::shared::test_dir("upgrade-pax-dup");
    // Build a tar.gz whose PAX extended header contains binary non-UTF-8 macOS xattr bytes
    // before a valid `path=codenomad-rs` record.
    let mut pax_body = Vec::new();
    let mut xattr_record = b"LIBARCHIVE.xattr.com.apple.provenance=\xff\xfe\x80\n".to_vec();
    let xattr_len = format!("{}", xattr_record.len() + 3); // tentative
    let total_xattr_len = {
        let mut n = xattr_record.len() + 2;
        loop {
            let candidate = format!("{n} ").len() + xattr_record.len();
            if candidate == n {
                break n;
            }
            n = candidate;
        }
    };
    let _ = xattr_len;
    pax_body.extend_from_slice(format!("{total_xattr_len} ").as_bytes());
    pax_body.append(&mut xattr_record);
    let path_rec = b"path=codenomad-rs\n";
    let total_path_len = format!("{} ", path_rec.len() + 3).len() + path_rec.len();
    pax_body.extend_from_slice(format!("{total_path_len} ").as_bytes());
    pax_body.extend_from_slice(path_rec);

    let mut tar = Vec::new();
    let push_entry = |tar: &mut Vec<u8>, name: &str, typeflag: u8, data: &[u8]| {
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        header[100..107].copy_from_slice(b"0000755");
        let size_oct = format!("{:011o}", data.len());
        header[124..135].copy_from_slice(size_oct.as_bytes());
        header[156] = typeflag;
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        header[148..156].fill(b' ');
        let sum: u64 = header.iter().map(|&b| b as u64).sum();
        header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        tar.extend_from_slice(&header);
        tar.extend_from_slice(data);
        let pad = (512 - (data.len() % 512)) % 512;
        tar.resize(tar.len() + pad, 0);
    };
    push_entry(&mut tar, "PaxHeader", b'x', &pax_body);
    push_entry(&mut tar, "ignored-short-name", b'0', b"macos-bin");
    tar.resize(tar.len() + 1024, 0);
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&tar).unwrap();
    let pax_tar_gz = gz.finish().unwrap();

    archive::extract(&pax_tar_gz, false, &root.join("pax")).unwrap();
    assert_eq!(fs::read(root.join("pax/codenomad-rs")).unwrap(), b"macos-bin");

    let dup_tar = make_tar_gz(&[("codenomad-rs", b"first"), ("codenomad-rs", b"second")]);
    assert!(archive::extract(&dup_tar, false, &root.join("dup-tar")).is_err());

    let dup_zip = make_zip(&[("codenomad-rs.exe", b"first"), ("./codenomad-rs.exe", b"second")]);
    assert!(archive::extract(&dup_zip, true, &root.join("dup-zip")).is_err());

    // PAX `size=` overrides a zero octal size field in the ustar header.
    let pax_payload = b"pax-size-bin";
    let mut size_pax_body = Vec::new();
    for rec in [b"path=codenomad-rs\n".as_slice(), b"size=12\n".as_slice()] {
        let mut n = rec.len() + 2;
        loop {
            let candidate = format!("{n} ").len() + rec.len();
            if candidate == n {
                break;
            }
            n = candidate;
        }
        size_pax_body.extend_from_slice(format!("{n} ").as_bytes());
        size_pax_body.extend_from_slice(rec);
    }
    let mut size_tar = Vec::new();
    push_entry(&mut size_tar, "PaxHeader", b'x', &size_pax_body);
    let mut zero_header = [0u8; 512];
    zero_header[..4].copy_from_slice(b"file");
    zero_header[100..107].copy_from_slice(b"0000755");
    zero_header[124..135].copy_from_slice(b"00000000000");
    zero_header[156] = b'0';
    zero_header[257..263].copy_from_slice(b"ustar\0");
    zero_header[263..265].copy_from_slice(b"00");
    zero_header[148..156].fill(b' ');
    let sum: u64 = zero_header.iter().map(|&b| b as u64).sum();
    zero_header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    size_tar.extend_from_slice(&zero_header);
    size_tar.extend_from_slice(pax_payload);
    size_tar.resize(size_tar.len() + (512 - pax_payload.len()), 0);
    size_tar.resize(size_tar.len() + 1024, 0);
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&size_tar).unwrap();
    let pax_size_tar_gz = gz.finish().unwrap();
    archive::extract(&pax_size_tar_gz, false, &root.join("pax-size")).unwrap();
    assert_eq!(fs::read(root.join("pax-size/codenomad-rs")).unwrap(), pax_payload);

    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn upgrade_skips_tag_lookup_when_no_candidate_stops_full_page_falls_back_rune_v_to_v_and_checks_redirects() {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    let (kp, key_id, pub_b64) = test_keypair();
    let root = crate::shared::test_dir("upgrade-edge-cases");
    let exe_path = root.join(if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" });
    fs::create_dir_all(&root).unwrap();
    fs::write(&exe_path, b"old").unwrap();
    let target = current_server_target().unwrap_or("linux-x86_64-server");

    // 1. No eligible candidate on Preview/Alpha must return UpToDate without calling /releases/tags/*.
    let tag_hits = Arc::new(AtomicUsize::new(0));
    let tag_hits_srv = tag_hits.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_empty = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let empty_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req.split_whitespace().nth(1).unwrap_or("");
            let (status, body) = if path.contains("/releases/tags/") {
                tag_hits_srv.fetch_add(1, Ordering::SeqCst);
                ("500 Internal Server Error", "rate limited")
            } else {
                ("200 OK", "[]")
            };
            let reply =
                format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            let _ = sock.write_all(reply.as_bytes()).await;
        }
    });
    let empty_ctx = Context {
        api_base: base_empty.clone(),
        download_base: base_empty,
        repo: "NeuralNomadsAI/CodeNomad".into(),
        current_version: "1.2.1".into(),
        target: target.into(),
        pubkey_raw: pub_b64.clone(),
        exe_path: exe_path.clone(),
        feed: Feed::Alpha,
        check_only: true,
        allow_loopback_http: true,
    };
    assert_eq!(run(&empty_ctx).await.unwrap(), Outcome::UpToDate("1.2.1".into()));
    assert_eq!(tag_hits.load(Ordering::SeqCst), 0, "no candidate must never query installed tag");
    empty_srv.abort();

    // 2. Full 100-item page stops pagination on Alpha once an eligible candidate is found, and
    //    stable installed version falls back from `rune-v1.2.1` (404) to `v1.2.1` (200).
    let alpha_ver = "1.3.0-alpha-20261205-cccccccc";
    let alpha_sig = sign_test_bytes(&kp, key_id, b"payload", "srv.tar.gz", alpha_ver);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_page = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let alpha_manifest = serde_json::to_vec(&json!({
        "version": alpha_ver,
        "platforms": { target: { "url": format!("{base_page}/a.tar.gz"), "signature": alpha_sig } }
    }))
    .unwrap();
    let mut full_page = vec![json!({
        "tag_name": format!("v{alpha_ver}"),
        "draft": false,
        "prerelease": true,
        "published_at": "2026-12-05T10:00:00Z",
        "assets": [{"name": "latest-rune.json"}]
    })];
    for i in 1..100 {
        full_page.push(json!({
            "tag_name": format!("v1.0.{i}"),
            "draft": false,
            "prerelease": false,
            "published_at": "2026-10-01T00:00:00Z",
            "assets": []
        }));
    }
    let full_page_json = serde_json::to_vec(&full_page).unwrap();
    let v_installed_json = serde_json::to_vec(&json!({
        "tag_name": "v1.2.1",
        "draft": false,
        "prerelease": false,
        "published_at": "2026-11-15T00:00:00Z",
        "assets": []
    }))
    .unwrap();
    let page2_hits = Arc::new(AtomicUsize::new(0));
    let page2_hits_srv = page2_hits.clone();
    let seen_tags = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_tags_srv = seen_tags.clone();
    let page_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req.split_whitespace().nth(1).unwrap_or("");
            let (status, body): (&str, &[u8]) = if path.contains("page=1") {
                ("200 OK", &full_page_json)
            } else if path.contains("page=2") {
                page2_hits_srv.fetch_add(1, Ordering::SeqCst);
                ("200 OK", b"[]")
            } else if let Some(tag) = path.strip_prefix("/repos/NeuralNomadsAI/CodeNomad/releases/tags/") {
                seen_tags_srv.lock().unwrap().push(tag.to_owned());
                if tag == "v1.2.1" { ("200 OK", &v_installed_json) } else { ("404 Not Found", b"{}") }
            } else if path.ends_with("/latest-rune.json") {
                ("200 OK", &alpha_manifest)
            } else {
                ("404 Not Found", b"{}")
            };
            let head = format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
            let _ = sock.write_all(head.as_bytes()).await;
            let _ = sock.write_all(body).await;
        }
    });
    let page_ctx = Context {
        api_base: base_page.clone(),
        download_base: base_page,
        repo: "NeuralNomadsAI/CodeNomad".into(),
        current_version: "1.2.1".into(),
        target: target.into(),
        pubkey_raw: pub_b64.clone(),
        exe_path: exe_path.clone(),
        feed: Feed::Alpha,
        check_only: true,
        allow_loopback_http: true,
    };
    assert_eq!(
        run(&page_ctx).await.unwrap(),
        Outcome::Available { current: "1.2.1".into(), next: alpha_ver.into(), tag: format!("v{alpha_ver}") }
    );
    assert_eq!(page2_hits.load(Ordering::SeqCst), 0, "Alpha must stop after a full page with an eligible candidate");
    assert_eq!(*seen_tags.lock().unwrap(), vec!["rune-v1.2.1", "v1.2.1"]);
    page_srv.abort();

    // 3. Redirect policy: safe loopback redirect succeeds; non-loopback HTTP and >5-hop loop fail.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let base_redir = format!("http://127.0.0.1:{port}");
    let redir_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req.split_whitespace().nth(1).unwrap_or("");
            let reply = if path.starts_with("/repos/safe/ok/") {
                format!(
                    "HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:{port}/safe-target\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                )
            } else if path == "/safe-target" {
                "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n[]".to_owned()
            } else if path.starts_with("/repos/bad/http/") {
                "HTTP/1.1 302 Found\r\nlocation: http://example.invalid/evil\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_owned()
            } else {
                format!(
                    "HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:{port}/loop\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                )
            };
            let _ = sock.write_all(reply.as_bytes()).await;
        }
    });
    let safe_ctx = Context {
        api_base: base_redir.clone(),
        download_base: base_redir.clone(),
        repo: "safe/ok".into(),
        current_version: "1.2.1".into(),
        target: target.into(),
        pubkey_raw: pub_b64.clone(),
        exe_path: exe_path.clone(),
        feed: Feed::Stable,
        check_only: true,
        allow_loopback_http: true,
    };
    assert_eq!(run(&safe_ctx).await.unwrap(), Outcome::UpToDate("1.2.1".into()));

    let unsafe_http_ctx = Context {
        api_base: base_redir.clone(),
        download_base: base_redir.clone(),
        repo: "bad/http".into(),
        current_version: "1.2.1".into(),
        target: target.into(),
        pubkey_raw: pub_b64.clone(),
        exe_path: exe_path.clone(),
        feed: Feed::Stable,
        check_only: true,
        allow_loopback_http: true,
    };
    assert!(run(&unsafe_http_ctx).await.is_err(), "redirect to non-loopback HTTP must be refused");

    let loop_ctx = Context { repo: "bad/loop".into(), ..unsafe_http_ctx };
    assert!(run(&loop_ctx).await.is_err(), "redirect loop exceeding MAX_REDIRECTS must be refused");

    redir_srv.abort();
    let _ = fs::remove_dir_all(&root);
}
