use std::{
    collections::BTreeMap,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use flate2::{Compression, write::GzEncoder};
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair as _},
};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpListener,
};

use super::{
    GithubRelease, RUNE_MANIFEST_FILENAME, UpdateCheckOutcome, UpdateError, UpdateFeed,
    UpdaterConfig, check_for_update, cleanup_staged, download_and_verify, extract_macos_app_bundle,
    fetch_release_candidate, github, is_alpha_label, macos_app_bundle_from_exe,
    minisign::Blake2b512, replace_file_atomically, select_release_candidate, sha256_hex_lowercase,
    swap_directory_atomically, validate_linux_appimage_target,
};

async fn fetch_release_candidate_with_policy(
    api_base: &str,
    repository: &str,
    current: &str,
    feed: UpdateFeed,
    allow_loopback_http: bool,
) -> Result<Option<super::DiscoveredRelease>, UpdateError> {
    github::fetch_release_candidate_with_policy(
        api_base,
        repository,
        current,
        feed,
        allow_loopback_http,
        false,
    )
    .await
}

fn run_async<F: std::future::Future<Output = ()>>(future: F) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build test runtime")
        .block_on(future);
}

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!(
        "cn-updater-alpha-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

struct MiniKeypair {
    key_id: [u8; 8],
    pair: Ed25519KeyPair,
    public_key_encoded: String,
}

impl MiniKeypair {
    fn generate(key_id: [u8; 8]) -> Self {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).expect("generate key");
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("parse key");
        let mut packet = Vec::with_capacity(42);
        packet.extend_from_slice(b"Ed");
        packet.extend_from_slice(&key_id);
        packet.extend_from_slice(pair.public_key().as_ref());
        let text = format!(
            "untrusted comment: minisign public key: alpha-test\n{}\n",
            BASE64.encode(&packet)
        );
        Self {
            key_id,
            pair,
            public_key_encoded: BASE64.encode(text.as_bytes()),
        }
    }

    fn sign(&self, bytes: &[u8], trusted_comment: &str) -> String {
        let mut hasher = Blake2b512::new();
        hasher.update(bytes);
        let digest = hasher.finalize();
        let data_sig = self.pair.sign(&digest);
        let mut packet = Vec::with_capacity(74);
        packet.extend_from_slice(b"ED");
        packet.extend_from_slice(&self.key_id);
        packet.extend_from_slice(data_sig.as_ref());
        let mut global_msg = Vec::with_capacity(64 + trusted_comment.len());
        global_msg.extend_from_slice(data_sig.as_ref());
        global_msg.extend_from_slice(trusted_comment.as_bytes());
        let global_sig = self.pair.sign(&global_msg);
        let text = format!(
            "untrusted comment: signature from alpha-test\n{}\ntrusted comment: {trusted_comment}\n{}\n",
            BASE64.encode(&packet),
            BASE64.encode(global_sig.as_ref()),
        );
        BASE64.encode(text.as_bytes())
    }
}

async fn start_mock_server(routes: BTreeMap<String, (&'static str, Vec<u8>)>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let routes = Arc::new(routes);
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let routes = Arc::clone(&routes);
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let target = head
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (status, body) = routes
                    .get(target)
                    .cloned()
                    .unwrap_or(("404 Not Found", b"{}".to_vec()));
                let header = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(header.as_bytes()).await;
                let _ = socket.write_all(&body).await;
            });
        }
    });
    format!("http://{addr}")
}

fn write_tar_entry(out: &mut Vec<u8>, name: &str, typeflag: u8, linkname: &str, payload: &[u8]) {
    let mut header = [0u8; 512];
    let name_bytes = name.as_bytes();
    header[..name_bytes.len()].copy_from_slice(name_bytes);
    header[100..107].copy_from_slice(if typeflag == b'5' {
        b"0000755"
    } else {
        b"0000644"
    });
    header[108..115].copy_from_slice(b"0000000");
    header[116..123].copy_from_slice(b"0000000");
    let size_octal = format!("{:011o}", payload.len());
    header[124..135].copy_from_slice(size_octal.as_bytes());
    header[136..147].copy_from_slice(b"00000000000");
    header[148..156].fill(b' ');
    header[156] = typeflag;
    let link_bytes = linkname.as_bytes();
    header[157..157 + link_bytes.len()].copy_from_slice(link_bytes);
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    let checksum: u32 = header.iter().map(|&b| b as u32).sum();
    let chk = format!("{checksum:06o}\0 ");
    header[148..156].copy_from_slice(chk.as_bytes());
    out.extend_from_slice(&header);
    out.extend_from_slice(payload);
    let rem = payload.len() % 512;
    if rem != 0 {
        out.resize(out.len() + (512 - rem), 0);
    }
}

fn build_tar_gz(path: &Path, entries: &[(&str, u8, &str, &[u8])]) {
    let mut raw = Vec::new();
    for &(name, kind, link, payload) in entries {
        write_tar_entry(&mut raw, name, kind, link, payload);
    }
    raw.extend_from_slice(&[0u8; 1024]);
    let file = fs::File::create(path).expect("create tar.gz");
    let mut gz = GzEncoder::new(file, Compression::default());
    gz.write_all(&raw).expect("write gz");
    gz.finish().expect("finish gz");
}

#[test]
fn update_feed_resolves_alpha_preview_and_stable_labels() {
    assert!(is_alpha_label("0.21.0-alpha-20261129-08f1a3ea"));
    assert!(is_alpha_label("v0.21.0-ALPHA.1"));
    assert!(!is_alpha_label("0.21.0-dev-20261129-08f1a3ea"));
    assert!(!is_alpha_label("0.21.0"));

    assert_eq!(UpdateFeed::parse("alpha"), Some(UpdateFeed::Alpha));
    assert_eq!(UpdateFeed::parse("PREVIEW"), Some(UpdateFeed::Preview));
    assert_eq!(UpdateFeed::parse("stable"), Some(UpdateFeed::Stable));
    assert_eq!(UpdateFeed::parse("nightly"), None);

    assert_eq!(
        UpdateFeed::resolve(None, "0.21.0-alpha-20261129-08f1a3ea"),
        UpdateFeed::Alpha
    );
    assert_eq!(
        UpdateFeed::resolve(None, "0.21.0-ALPHA.3"),
        UpdateFeed::Alpha
    );
    assert_eq!(
        UpdateFeed::resolve(None, "0.21.0-dev-20261129-08f1a3ea"),
        UpdateFeed::Preview
    );
    assert_eq!(UpdateFeed::resolve(None, "0.21.0"), UpdateFeed::Stable);
    assert_eq!(
        UpdateFeed::resolve(Some(UpdateFeed::Alpha), "0.21.0"),
        UpdateFeed::Alpha
    );
    assert_eq!(
        UpdateFeed::resolve(Some(UpdateFeed::Preview), "0.21.0-alpha-20261129-08f1a3ea"),
        UpdateFeed::Preview
    );
    assert_eq!(
        UpdateFeed::resolve(Some(UpdateFeed::Stable), "0.21.0-alpha-20261129-08f1a3ea"),
        UpdateFeed::Stable
    );
}

#[test]
fn release_candidate_selection_separates_alpha_preview_and_stable() {
    let mk = |tag: &str, published: &str, prerelease: bool, assets: &[&str]| GithubRelease {
        tag_name: tag.into(),
        draft: false,
        prerelease,
        published_at: Some(published.into()),
        asset_names: assets.iter().map(|s| (*s).into()).collect(),
    };
    let releases = vec![
        mk(
            "v0.22.0-alpha-20261129-08f1a3ea",
            "2026-11-29T02:00:00Z",
            true,
            &[RUNE_MANIFEST_FILENAME],
        ),
        mk(
            "v0.22.0-dev-20261128-aaaaaaaa",
            "2026-11-28T01:00:00Z",
            true,
            &[RUNE_MANIFEST_FILENAME],
        ),
        mk(
            "v0.21.0",
            "2026-11-20T00:00:00Z",
            false,
            &[RUNE_MANIFEST_FILENAME],
        ),
    ];

    // Alpha chooses newest across alpha/dev/final.
    let alpha =
        select_release_candidate(&releases, Some(&releases[2]), "0.21.0", UpdateFeed::Alpha)
            .expect("alpha candidate");
    assert_eq!(alpha.version, "0.22.0-alpha-20261129-08f1a3ea");
    assert!(alpha.preview_ordering.is_some());

    // Preview excludes -alpha and picks -dev.
    let preview =
        select_release_candidate(&releases, Some(&releases[2]), "0.21.0", UpdateFeed::Preview)
            .expect("preview candidate");
    assert_eq!(preview.version, "0.22.0-dev-20261128-aaaaaaaa");

    // Stable excludes all prereleases.
    let stable = select_release_candidate(&releases, None, "0.20.0", UpdateFeed::Stable)
        .expect("stable candidate");
    assert_eq!(stable.version, "0.21.0");
    assert!(stable.preview_ordering.is_none());

    // A newer final release supersedes an older alpha on the alpha feed.
    let final_newer = vec![
        mk(
            "v0.22.0",
            "2026-11-30T00:00:00Z",
            false,
            &[RUNE_MANIFEST_FILENAME],
        ),
        releases[0].clone(),
    ];
    let promoted = select_release_candidate(
        &final_newer,
        Some(&releases[0]),
        "0.22.0-alpha-20261129-08f1a3ea",
        UpdateFeed::Alpha,
    )
    .expect("final release on alpha feed");
    assert_eq!(promoted.version, "0.22.0");
}

#[test]
fn github_api_discovery_supports_alpha_preview_stable_and_end_to_end_verify() {
    run_async(async {
        let key = MiniKeypair::generate(*b"ALPHAKEY");
        let payload = b"fake-signed-rune-alpha-installer";
        let version = "1.2.0-alpha-20261130-b8fd2aa1";
        let tag = format!("v{version}");
        let sig = key.sign(
            payload,
            &format!("timestamp:1764381600\tfile:setup.exe\tversion:{version}\tprehashed"),
        );

        // Production fetch_release_candidate refuses plain HTTP even on loopback.
        assert!(matches!(
            fetch_release_candidate(
                "http://127.0.0.1:9999",
                "NeuralNomadsAI/CodeNomad",
                "0.21.0",
                UpdateFeed::Alpha,
            )
            .await,
            Err(UpdateError::InvalidUrl { .. })
        ));

        let releases_json = serde_json::json!([
            {
                "tag_name": tag,
                "draft": false,
                "prerelease": true,
                "published_at": "2026-11-30T02:00:00Z",
                "assets": [{"name": RUNE_MANIFEST_FILENAME}]
            },
            {
                "tag_name": "v0.22.0-dev-20261128-aaaaaaaa",
                "draft": false,
                "prerelease": true,
                "published_at": "2026-11-28T01:00:00Z",
                "assets": [{"name": RUNE_MANIFEST_FILENAME}]
            },
            {
                "tag_name": "v0.21.0",
                "draft": false,
                "prerelease": false,
                "published_at": "2026-11-20T00:00:00Z",
                "assets": [{"name": RUNE_MANIFEST_FILENAME}]
            }
        ]);
        let installed_old_json = serde_json::json!({
            "tag_name": "v0.20.0-alpha-20261101-11111111",
            "draft": false,
            "prerelease": true,
            "published_at": "2026-11-01T00:00:00Z",
            "assets": [{"name": RUNE_MANIFEST_FILENAME}]
        });

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let base_url = format!("http://{addr}");
        let manifest_body = serde_json::json!({
            "version": version,
            "platforms": {
                "windows-x86_64-rune": {
                    "url": format!("{base_url}/artifacts/setup.exe"),
                    "signature": sig,
                    "sha256": sha256_hex_lowercase(payload),
                }
            }
        });
        let mut routes: BTreeMap<String, (&'static str, Vec<u8>)> = BTreeMap::new();
        routes.insert(
            "/repos/NeuralNomadsAI/CodeNomad/releases?per_page=30".into(),
            ("200 OK", serde_json::to_vec(&releases_json).unwrap()),
        );
        routes.insert(
            "/repos/NeuralNomadsAI/CodeNomad/releases/tags/v0.20.0-alpha-20261101-11111111".into(),
            ("200 OK", serde_json::to_vec(&installed_old_json).unwrap()),
        );
        routes.insert(
            "/repos/NeuralNomadsAI/CodeNomad/releases?per_page=100&page=1".into(),
            ("200 OK", serde_json::to_vec(&releases_json).unwrap()),
        );
        routes.insert(
            format!(
                "/repos/NeuralNomadsAI/CodeNomad/releases/download/{tag}/{RUNE_MANIFEST_FILENAME}"
            ),
            ("200 OK", serde_json::to_vec(&manifest_body).unwrap()),
        );
        routes.insert("/artifacts/setup.exe".into(), ("200 OK", payload.to_vec()));
        let routes = Arc::new(routes);
        let server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let routes = Arc::clone(&routes);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]);
                    let target = head
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let (status, body) = routes
                        .get(target)
                        .cloned()
                        .unwrap_or(("404 Not Found", b"{}".to_vec()));
                    let header = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                });
            }
        });

        // 1. Alpha discovers off-page installed tag via /releases/tags/... and verifies end-to-end.
        let discovered = fetch_release_candidate_with_policy(
            &base_url,
            "NeuralNomadsAI/CodeNomad",
            "0.20.0-alpha-20261101-11111111",
            UpdateFeed::Alpha,
            true,
        )
        .await
        .expect("alpha fetch")
        .expect("alpha candidate");
        assert_eq!(discovered.candidate.version, version);
        assert!(discovered.candidate.preview_ordering.is_some());

        let mut cfg = UpdaterConfig::for_target(
            "0.20.0-alpha-20261101-11111111",
            &discovered.manifest_url,
            &key.public_key_encoded,
            "windows-x86_64-rune",
        )
        .with_loopback_http_for_tests();
        if let Some(ordering) = discovered.candidate.preview_ordering.clone() {
            cfg = cfg.with_preview_ordering(&discovered.candidate.version, ordering);
        }
        let info = match check_for_update(&cfg).await.expect("manifest check") {
            UpdateCheckOutcome::Available(info) => info,
            other => panic!("expected Available, got {other:?}"),
        };
        let stage_root = temp_dir("e2e-stage");
        let staged = download_and_verify(&cfg, &info, &stage_root)
            .await
            .expect("download and verify");
        assert_eq!(fs::read(&staged.artifact_path).unwrap(), payload);
        cleanup_staged(&staged).expect("cleanup");
        let _ = fs::remove_dir_all(&stage_root);

        // 2. Preview ignores the -alpha release and picks -dev.
        let preview = fetch_release_candidate_with_policy(
            &base_url,
            "NeuralNomadsAI/CodeNomad",
            "0.21.0",
            UpdateFeed::Preview,
            true,
        )
        .await
        .expect("preview fetch")
        .expect("preview candidate");
        assert_eq!(preview.candidate.version, "0.22.0-dev-20261128-aaaaaaaa");

        // 3. Stable picks v0.21.0 for 0.20.0 and None when already on 0.21.0.
        let stable = fetch_release_candidate_with_policy(
            &base_url,
            "NeuralNomadsAI/CodeNomad",
            "0.20.0",
            UpdateFeed::Stable,
            true,
        )
        .await
        .expect("stable fetch")
        .expect("stable candidate");
        assert_eq!(stable.candidate.version, "0.21.0");
        for (feed, latest) in [
            (UpdateFeed::Stable, "0.21.0"),
            (UpdateFeed::Preview, "0.22.0-dev-20261128-aaaaaaaa"),
            (UpdateFeed::Alpha, version),
        ] {
            for current in [latest, "2.0.0"] {
                assert!(
                    fetch_release_candidate_with_policy(
                        &base_url,
                        "NeuralNomadsAI/CodeNomad",
                        current,
                        feed,
                        true,
                    )
                    .await
                    .expect("successful check")
                    .is_none(),
                    "{feed:?} should not offer an update for {current}"
                );
            }
        }

        server.abort();
    });
}

#[test]
fn stable_discovery_checks_older_pages_before_offering_an_update() {
    run_async(async {
        let mut routes: BTreeMap<String, (&'static str, Vec<u8>)> = BTreeMap::new();
        let alpha = serde_json::json!({
            "tag_name": "v0.22.0-alpha-20261129-01234567",
            "draft": false,
            "prerelease": true,
            "published_at": "2026-11-29T00:00:00Z",
            "assets": [{"name": RUNE_MANIFEST_FILENAME}]
        });
        let mut first_page = vec![alpha; 99];
        first_page.push(serde_json::json!({
            "tag_name": "rune-v0.19.1",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-11-29T00:00:00Z",
            "assets": [{"name": RUNE_MANIFEST_FILENAME}]
        }));
        routes.insert(
            "/repos/NeuralNomadsAI/CodeNomad/releases?per_page=100&page=1".into(),
            ("200 OK", serde_json::to_vec(&first_page).unwrap()),
        );
        routes.insert(
            "/repos/NeuralNomadsAI/CodeNomad/releases?per_page=100&page=2".into(),
            (
                "200 OK",
                serde_json::to_vec(&serde_json::json!([
                    {
                        "tag_name": "v0.22.0",
                        "draft": false,
                        "prerelease": false,
                        "published_at": "2026-11-29T00:00:00Z",
                        "assets": [{"name": "latest.json"}]
                    },
                    {
                        "tag_name": "rune-v0.21.0",
                        "draft": false,
                        "prerelease": false,
                        "published_at": "2026-11-20T00:00:00Z",
                        "assets": [{"name": RUNE_MANIFEST_FILENAME}]
                    }
                ]))
                .unwrap(),
            ),
        );
        let base_url = start_mock_server(routes).await;
        let found = fetch_release_candidate_with_policy(
            &base_url,
            "NeuralNomadsAI/CodeNomad",
            "0.20.0",
            UpdateFeed::Stable,
            true,
        )
        .await
        .expect("stable fallback")
        .expect("rune-v0.21.0 expected");
        assert_eq!(found.candidate.version, "0.21.0");
        assert!(found.candidate.requires_signed_manifest());
        assert!(found.candidate.preview_ordering.is_none());
    });
}

#[test]
fn android_discovers_the_signed_apk_and_requires_a_signed_alpha_manifest() {
    run_async(async {
        const REPO: &str = "NeuralNomadsAI/CodeNomad";
        const CURRENT: &str = "1.1.0-alpha.1";
        const VERSION: &str = "1.2.0-alpha.1";
        const MANIFEST: &str =
            "/repos/NeuralNomadsAI/CodeNomad/releases/download/v1.2.0-alpha.1/latest-rune.json";
        let tag = format!("v{VERSION}");
        let apk = super::manifest::android_apk_name(VERSION);
        let url = format!("https://github.com/{REPO}/releases/download/{tag}/{apk}");
        let release = |tag: &str, day: &str, assets: &[&str]| {
            serde_json::json!({
                "tag_name": tag,
                "draft": false,
                "prerelease": true,
                "published_at": format!("2026-11-{day}T00:00:00Z"),
                "assets": assets.iter().map(|name| serde_json::json!({"name": name})).collect::<Vec<_>>(),
            })
        };
        let debug_releases = serde_json::Value::Array(vec![
            release(
                "v1.3.0-alpha.1",
                "23",
                &[
                    RUNE_MANIFEST_FILENAME,
                    "latest-rune.json.sig",
                    "CodeNomad-Rune-android-arm64-1.3.0-alpha.1-debug.apk"
                ]
            );
            100
        ]);
        let releases = serde_json::json!([
            release(
                &tag,
                "22",
                &[RUNE_MANIFEST_FILENAME, "latest-rune.json.sig", &apk]
            ),
            release("v1.1.0-alpha.1", "21", &[RUNE_MANIFEST_FILENAME])
        ]);
        let key = MiniKeypair::generate(*b"android!");
        let comment = format!("version:{VERSION}");
        let payload = b"Rune ARM64 APK";
        let manifest = serde_json::to_vec(&serde_json::json!({
            "version": VERSION,
            "platforms": { "android-arm64": {
                "url": url,
                "signature": key.sign(payload, &comment),
                "sha256": sha256_hex_lowercase(payload),
            }},
        }))
        .unwrap();
        let detached = key.sign(&manifest, &comment);
        for signed in [true, false] {
            let mut routes = BTreeMap::from([
                (
                    format!("/repos/{REPO}/releases?per_page=100&page=1"),
                    ("200 OK", debug_releases.to_string().into_bytes()),
                ),
                (
                    format!("/repos/{REPO}/releases?per_page=100&page=2"),
                    ("200 OK", releases.to_string().into_bytes()),
                ),
                (MANIFEST.into(), ("200 OK", manifest.clone())),
            ]);
            if signed {
                routes.insert(
                    format!("{MANIFEST}.sig"),
                    ("200 OK", detached.as_bytes().to_vec()),
                );
            }
            let base = start_mock_server(routes).await;
            let found = github::fetch_release_candidate_with_policy(
                &base,
                REPO,
                CURRENT,
                UpdateFeed::Alpha,
                true,
                true,
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(found.candidate.version, VERSION);
            assert!(found.candidate.preview_ordering.is_some());
            let cfg = UpdaterConfig::for_target(
                CURRENT,
                &found.manifest_url,
                &key.public_key_encoded,
                super::ANDROID_TARGET,
            )
            .with_release_candidate(&found.candidate)
            .with_loopback_http_for_tests();
            if signed {
                let UpdateCheckOutcome::Available(info) = check_for_update(&cfg).await.unwrap()
                else {
                    panic!("expected an available APK");
                };
                assert_eq!(
                    info.url,
                    found.candidate.android_apk_url(REPO).unwrap().as_str()
                );
            } else {
                assert!(check_for_update(&cfg).await.is_err());
            }
        }
    });
}

#[test]
fn stable_arm64_update_requires_both_signatures_hash_and_strictly_newer_version() {
    run_async(async {
        const VERSION: &str = "1.10.0";
        const TARGET: &str = "linux-aarch64-rune";
        const MANIFEST: &str =
            "/repos/NeuralNomadsAI/CodeNomad/releases/download/rune-v1.10.0/latest-rune.json";
        let payload = b"Rune ARM64 AppImage";
        let key = MiniKeypair::generate(*b"stable!!");
        let payload_server = start_mock_server(BTreeMap::from([(
            "/CodeNomad-Rune-linux-arm64-1.10.0.AppImage".into(),
            ("200 OK", payload.to_vec()),
        )]))
        .await;
        let release = serde_json::json!({
            "tag_name": "rune-v1.10.0",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-11-30T14:00:00Z",
            "assets": [{"name": RUNE_MANIFEST_FILENAME}],
        });
        let manifest = serde_json::to_vec(&serde_json::json!({
            "version": VERSION,
            "platforms": {
                TARGET: {
                    "url": format!("{payload_server}/CodeNomad-Rune-linux-arm64-1.10.0.AppImage"),
                    "signature": key.sign(payload, "version:1.10.0"),
                    "sha256": sha256_hex_lowercase(payload),
                }
            }
        }))
        .unwrap();
        let manifest_signature = key.sign(&manifest, "version:1.10.0");
        let mut tampered_manifest = manifest.clone();
        tampered_manifest.push(b' ');
        let server = start_mock_server(BTreeMap::from([
            (
                "/repos/NeuralNomadsAI/CodeNomad/releases?per_page=100&page=1".into(),
                ("200 OK", serde_json::to_vec(&[release]).unwrap()),
            ),
            (MANIFEST.into(), ("200 OK", manifest)),
            (
                format!("{MANIFEST}.sig"),
                ("200 OK", manifest_signature.as_bytes().to_vec()),
            ),
            ("/modified.json".into(), ("200 OK", tampered_manifest)),
            (
                "/modified.json.sig".into(),
                ("200 OK", manifest_signature.into_bytes()),
            ),
        ]))
        .await;
        let discovered = fetch_release_candidate_with_policy(
            &server,
            "NeuralNomadsAI/CodeNomad",
            "1.9.9",
            UpdateFeed::Stable,
            true,
        )
        .await
        .unwrap()
        .expect("newer stable release");
        assert!(discovered.candidate.preview_ordering.is_none());
        assert!(discovered.candidate.requires_signed_manifest());
        assert_eq!(discovered.manifest_url, format!("{server}{MANIFEST}"));
        let cfg = UpdaterConfig::for_target(
            "1.9.9",
            discovered.manifest_url,
            key.public_key_encoded,
            TARGET,
        )
        .with_loopback_http_for_tests()
        .with_release_candidate(&discovered.candidate);
        let UpdateCheckOutcome::Available(info) = check_for_update(&cfg).await.unwrap() else {
            panic!("new stable release must be installable");
        };
        let root = temp_dir("stable-arm64");
        let staged = download_and_verify(&cfg, &info, &root).await.unwrap();
        assert!(
            staged
                .artifact_path
                .ends_with("codenomad-rune-update-1.10.0.AppImage")
        );
        assert_eq!(fs::read(&staged.artifact_path).unwrap(), payload);
        assert_eq!(staged.sha256, sha256_hex_lowercase(payload));
        cleanup_staged(&staged).unwrap();

        let mut bad_hash = info.clone();
        bad_hash.sha256 = Some("0".repeat(64));
        assert!(matches!(
            download_and_verify(&cfg, &bad_hash, &root).await,
            Err(UpdateError::HashMismatch { .. })
        ));
        let mut newer = cfg.clone();
        newer.current_version = "1.11.0".into();
        assert!(matches!(
            check_for_update(&newer).await,
            Err(UpdateError::DowngradeRefused { .. })
        ));
        assert!(matches!(
            download_and_verify(&newer, &info, &root).await,
            Err(UpdateError::DowngradeRefused { .. })
        ));
        newer.current_version = "1.10.0+build.2".into();
        assert!(matches!(
            check_for_update(&newer).await,
            Ok(UpdateCheckOutcome::UpToDate { .. })
        ));
        let mut modified = cfg.clone();
        modified.manifest_url = format!("{server}/modified.json");
        assert!(matches!(
            check_for_update(&modified).await,
            Err(UpdateError::SignatureVerificationFailed { .. })
        ));
        fs::remove_dir_all(root).unwrap();
    });
}

#[test]
fn stable_legacy_tag_still_requires_a_detached_manifest_signature() {
    run_async(async {
        let key = MiniKeypair::generate(*b"legacy!!");
        let target = "linux-aarch64-rune";
        let manifest = serde_json::json!({
            "version": "1.2.0",
            "platforms": {
                target: {
                    "url": "https://github.com/example/project/releases/download/v1.2.0/setup.AppImage",
                    "signature": key.sign(b"setup", "version:1.2.0"),
                    "sha256": sha256_hex_lowercase(b"setup"),
                }
            }
        });
        let server = start_mock_server(BTreeMap::from([(
            "/latest-rune.json".into(),
            ("200 OK", serde_json::to_vec(&manifest).unwrap()),
        )]))
        .await;
        let cfg = UpdaterConfig::for_target(
            "1.1.0",
            format!("{server}/latest-rune.json"),
            key.public_key_encoded,
            target,
        )
        .with_loopback_http_for_tests()
        .with_release_candidate(&super::ReleaseCandidate {
            tag: "v1.2.0".into(),
            version: "1.2.0".into(),
            preview_ordering: None,
        });
        assert!(matches!(
            check_for_update(&cfg).await,
            Err(UpdateError::Http { reason }) if reason.contains("404")
        ));
    });
}

#[test]
fn unavailable_release_list_is_an_error_on_every_feed() {
    run_async(async {
        const LISTS: [&str; 2] = [
            "/repos/NeuralNomadsAI/CodeNomad/releases?per_page=30",
            "/repos/NeuralNomadsAI/CodeNomad/releases?per_page=100&page=1",
        ];
        let routes = |body: &[u8]| {
            LISTS
                .into_iter()
                .map(|path| (path.into(), ("200 OK", body.to_vec())))
                .collect()
        };
        let missing = start_mock_server(BTreeMap::new()).await;
        let malformed = start_mock_server(routes(b"{}")).await;
        let invalid_entry = start_mock_server(routes(b"[{}]")).await;
        let empty = start_mock_server(routes(b"[]")).await;

        for feed in [UpdateFeed::Stable, UpdateFeed::Preview, UpdateFeed::Alpha] {
            let check = |base| {
                fetch_release_candidate_with_policy(
                    base,
                    "NeuralNomadsAI/CodeNomad",
                    "1.2.0",
                    feed,
                    true,
                )
            };
            assert!(matches!(
                check(&missing).await,
                Err(UpdateError::Http { .. })
            ));
            assert!(matches!(
                check(&malformed).await,
                Err(UpdateError::InvalidManifest { .. })
            ));
            assert!(matches!(
                check(&invalid_entry).await,
                Err(UpdateError::InvalidManifest { .. })
            ));
            assert_eq!(check(&empty).await.unwrap(), None);
        }
    });
}

#[test]
fn publication_order_only_falls_back_to_semver_if_the_installed_tag_is_absent() {
    run_async(async {
        let latest = serde_json::json!([{
            "tag_name": "v1.2.0-dev-20261130-aaaaaaaa",
            "draft": false,
            "prerelease": true,
            "published_at": "2026-11-30T14:00:00Z",
            "assets": [{"name": RUNE_MANIFEST_FILENAME}],
        }]);
        let routes = BTreeMap::from([(
            "/repos/NeuralNomadsAI/CodeNomad/releases?per_page=100&page=1".into(),
            ("200 OK", serde_json::to_vec(&latest).unwrap()),
        )]);
        let absent = start_mock_server(routes.clone()).await;
        let mut failing_routes = routes;
        failing_routes.insert(
            "/repos/NeuralNomadsAI/CodeNomad/releases/tags/v1.2.0-dev-20261130-bbbbbbbb".into(),
            ("503 Service Unavailable", b"{}".to_vec()),
        );
        let unavailable = start_mock_server(failing_routes).await;

        for feed in [UpdateFeed::Preview, UpdateFeed::Alpha] {
            let check = |base| {
                fetch_release_candidate_with_policy(
                    base,
                    "NeuralNomadsAI/CodeNomad",
                    "1.2.0-dev-20261130-bbbbbbbb",
                    feed,
                    true,
                )
            };
            assert_eq!(check(&absent).await.unwrap(), None);
            assert!(matches!(
                check(&unavailable).await,
                Err(UpdateError::Http { .. })
            ));
        }
    });
}

#[test]
fn macos_bundle_extraction_and_atomic_swap_validate_paths_and_reject_escapes() {
    assert_eq!(
        macos_app_bundle_from_exe(Path::new(
            "/Applications/CodeNomad Rune.app/Contents/MacOS/codenomad-rune"
        )),
        Some(PathBuf::from("/Applications/CodeNomad Rune.app"))
    );
    assert_eq!(
        macos_app_bundle_from_exe(Path::new("/usr/local/bin/codenomad-rune")),
        None
    );

    let root = temp_dir("macos-archive");
    let valid_tar = root.join("valid.app.tar.gz");
    build_tar_gz(
        &valid_tar,
        &[
            ("CodeNomad Rune.app/", b'5', "", b""),
            ("CodeNomad Rune.app/Contents/", b'5', "", b""),
            ("CodeNomad Rune.app/Contents/MacOS/", b'5', "", b""),
            (
                "CodeNomad Rune.app/Contents/MacOS/codenomad-rune",
                b'0',
                "",
                b"new-binary-v2",
            ),
        ],
    );
    let extract_dir = root.join("extracted");
    let app_path = extract_macos_app_bundle(&valid_tar, &extract_dir, 1024 * 1024)
        .expect("valid .app.tar.gz must extract");
    assert_eq!(
        fs::read(app_path.join("Contents/MacOS/codenomad-rune")).unwrap(),
        b"new-binary-v2"
    );

    // Atomic swap replaces an existing bundle cleanly.
    let target_app = root.join("CodeNomad Rune.app");
    fs::create_dir_all(target_app.join("Contents/MacOS")).unwrap();
    fs::write(
        target_app.join("Contents/MacOS/codenomad-rune"),
        b"old-binary-v1",
    )
    .unwrap();
    swap_directory_atomically(&app_path, &target_app).expect("atomic swap");
    assert_eq!(
        fs::read(target_app.join("Contents/MacOS/codenomad-rune")).unwrap(),
        b"new-binary-v2"
    );

    // Reject path traversal (`..`).
    let bad_traversal = root.join("traversal.app.tar.gz");
    build_tar_gz(
        &bad_traversal,
        &[
            ("CodeNomad Rune.app/", b'5', "", b""),
            ("CodeNomad Rune.app/../escape.txt", b'0', "", b"evil"),
        ],
    );
    let bad_dir = root.join("bad-traversal");
    assert!(extract_macos_app_bundle(&bad_traversal, &bad_dir, 1024 * 1024).is_err());
    assert!(!bad_dir.exists(), "failed extraction must clean up");

    // Reject escaping symlink.
    let bad_symlink = root.join("symlink.app.tar.gz");
    build_tar_gz(
        &bad_symlink,
        &[
            ("CodeNomad Rune.app/", b'5', "", b""),
            (
                "CodeNomad Rune.app/Contents/escape",
                b'2',
                "../../outside",
                b"",
            ),
        ],
    );
    assert!(extract_macos_app_bundle(&bad_symlink, &root.join("bad-sym"), 1024 * 1024).is_err());

    // Reject multiple top-level entries.
    let bad_multi = root.join("multi.app.tar.gz");
    build_tar_gz(
        &bad_multi,
        &[
            ("CodeNomad Rune.app/", b'5', "", b""),
            ("Other.app/", b'5', "", b""),
        ],
    );
    assert!(extract_macos_app_bundle(&bad_multi, &root.join("bad-multi"), 1024 * 1024).is_err());

    // Reject hardlinks.
    let bad_hardlink = root.join("hardlink.app.tar.gz");
    build_tar_gz(
        &bad_hardlink,
        &[
            ("CodeNomad Rune.app/", b'5', "", b""),
            (
                "CodeNomad Rune.app/Contents/link",
                b'1',
                "CodeNomad Rune.app/Contents/orig",
                b"",
            ),
        ],
    );
    assert!(extract_macos_app_bundle(&bad_hardlink, &root.join("bad-hl"), 1024 * 1024).is_err());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn macos_install_requires_plist_and_both_executables() {
    use super::stage::validate_macos_install_bundle as validate;

    let root = temp_dir("macos-install");
    let contents = root.join("Contents");
    let binaries = contents.join("MacOS");
    fs::create_dir_all(&binaries).unwrap();
    assert!(validate(&root).is_err());
    let plist = contents.join("Info.plist");
    fs::write(&plist, b"<plist/>").unwrap();
    for name in ["codenomad-rune", "codenomad-rs"] {
        assert!(validate(&root).is_err());
        let exe = binaries.join(name);
        fs::write(&exe, b"binary").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(validate(&root).is_err());
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    validate(&root).unwrap();
    fs::write(&plist, b"").unwrap();
    assert!(validate(&root).is_err());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn linux_appimage_validation_and_atomic_replacement_work() {
    let root = temp_dir("linux-appimage");
    let target = root.join("CodeNomad-Rune.AppImage");
    let staged = root.join("staged.AppImage");
    fs::write(&target, b"old-appimage").unwrap();
    fs::write(&staged, b"new-appimage-v2").unwrap();

    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(validate_linux_appimage_target(&target).is_err());
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(validate_linux_appimage_target(&target).unwrap(), target);
    assert!(validate_linux_appimage_target(Path::new("relative.AppImage")).is_err());
    assert!(validate_linux_appimage_target(&root).is_err());
    assert!(validate_linux_appimage_target(&root.join("missing.AppImage")).is_err());

    let mount = root.join("mount");
    fs::create_dir(&mount).unwrap();
    let exe = mount.join("codenomad-rune");
    fs::write(&exe, b"app").unwrap();
    assert_eq!(
        super::stage::mounted_appimage(&exe, &mount, &target),
        Some(target.clone())
    );
    assert!(super::stage::mounted_appimage(&staged, &mount, &target).is_none());

    replace_file_atomically(&staged, &target).expect("atomic file replace");
    assert_eq!(fs::read(&target).unwrap(), b"new-appimage-v2");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn node_updater_artifacts_minisign_signature_verifies_in_rust() {
    // Generated by `scripts/rune/updater-artifacts.mjs` `signArtifact(...)` over the exact
    // test vector below; proves cross-language minisign ED (BLAKE2b-512) compatibility.
    const PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDUyNTU0RTQ1MzIzMDMyMzYKUldSU1ZVNUZNakF5Tm5tMVZpNlA1bFQ1UUhpeEV1aXBpNmVRSDRVNjVwVysxK0Rqa1F1dEJKWmsK";
    const SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIGNvZGVub21hZCBydW5lIHVwZGF0ZXIKUlVSU1ZVNUZNakF5Tm0xVGorOXVBVFpjK3p1N3RRVndQb3RpN1R4ekNHY0xVMFo0eGtjSkE4NjVDSThidzhNTXlBdzU2dmR2aEVaam8xMUVEYjl5dHFuMUxMeDk5cXUwTkEwPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzY0MzgxNjAwCWZpbGU6Q29kZU5vbWFkLVJ1bmUtd2luZG93cy14NjQtMC4yMi4wLWFscGhhLTIwMjYxMTI5LTA4ZjFhM2VhLXNldHVwLmV4ZQl2ZXJzaW9uOjAuMjIuMC1hbHBoYS0yMDI2MTEyOS0wOGYxYTNlYQlwcmVoYXNoZWQKaDJDU2d1Mm0vRE9wSkJwRzZDTEM1S2RJcjFIbk5ORFdVclE3aHZiNDNMZHl4NGN2bEVPdDQxMU9zZ2R0bS9OdmFsNjNVRkFBYUI3ai9mdWt4ZWgzQUE9PQo=";
    const PAYLOAD: &[u8] = b"codenomad-rune-cross-compat-vector";
    const VERSION: &str = "0.22.0-alpha-20261129-08f1a3ea";

    let _pubkey = super::parse_public_key(PUBKEY).expect("parse node-generated pubkey");
    let verified = super::verify_minisign(PAYLOAD, SIGNATURE, PUBKEY)
        .expect("Rust verifier must accept Node updater-artifacts.mjs minisign signature");
    assert_eq!(verified.signed_version.as_deref(), Some(VERSION));
    assert_eq!(
        verified.algorithm,
        super::MinisignAlgorithm::PrehashedBlake2b512
    );
}

#[test]
fn macos_archive_extraction_ignores_binary_pax_xattrs_and_rejects_exact_alpha_boundaries() {
    assert!(is_alpha_label("1.2.0-alpha"));
    assert!(is_alpha_label("1.2.0-alpha+build.1"));
    assert!(is_alpha_label("1.2.0-alpha-20261129-abcdef12"));
    assert!(is_alpha_label("1.2.0-alpha.1"));
    assert!(!is_alpha_label("1.2.0-alphabet"));
    assert!(!is_alpha_label("1.2.0-dev-20261129-abcdef12"));

    // Build a .app.tar.gz containing a PAX extended header (`typeflag = 'x'`) with a binary
    // `SCHILY.xattr.com.apple.provenance` value containing invalid UTF-8 bytes, as emitted by
    // macOS bsdtar when xattrs are present.
    let root = temp_dir("macos-pax-binary");
    let archive = root.join("binary-xattr.app.tar.gz");
    let mut pax_record = Vec::new();
    let mut body = b"SCHILY.xattr.com.apple.provenance=".to_vec();
    body.extend_from_slice(&[0x01, 0x02, 0xFF, 0xFE, 0x80, b'\n']);
    // Length prefix includes itself + space + body.
    let mut total_len = body.len() + 3;
    loop {
        let prefix = format!("{total_len} ");
        let candidate = prefix.len() + body.len();
        if candidate == total_len {
            pax_record.extend_from_slice(prefix.as_bytes());
            pax_record.extend_from_slice(&body);
            break;
        }
        total_len = candidate;
    }

    build_tar_gz(
        &archive,
        &[
            ("CodeNomad Rune.app/", b'5', "", b""),
            ("CodeNomad Rune.app/Contents/", b'5', "", b""),
            ("PaxHeader/Info.plist", b'x', "", &pax_record),
            (
                "CodeNomad Rune.app/Contents/Info.plist",
                b'0',
                "",
                b"<plist/>",
            ),
        ],
    );

    let extracted = extract_macos_app_bundle(&archive, &root.join("out"), 1024 * 1024)
        .expect("binary macOS SCHILY.xattr PAX record must be ignored without UTF-8 error");
    assert_eq!(
        fs::read(extracted.join("Contents/Info.plist")).unwrap(),
        b"<plist/>"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn desktop_alpha_paginates_past_non_rune_releases_to_discover_rune_release() {
    run_async(async {
        let tauri_release = serde_json::json!({
            "tag_name": "v1.2.1-dev-20261203-11111111",
            "draft": false,
            "prerelease": true,
            "published_at": "2026-12-03T12:00:00Z",
            "assets": [{"name": "latest.json"}]
        });
        let page1 = vec![tauri_release; 100];
        let page2 = serde_json::json!([
            {
                "tag_name": "rune-v1.2.1",
                "draft": false,
                "prerelease": false,
                "published_at": "2026-12-03T10:00:00Z",
                "assets": [{"name": RUNE_MANIFEST_FILENAME}]
            },
            {
                "tag_name": "v1.2.1-alpha-20261202-b4e646c6",
                "draft": false,
                "prerelease": true,
                "published_at": "2026-12-02T10:00:00Z",
                "assets": [{"name": RUNE_MANIFEST_FILENAME}]
            }
        ]);
        let routes = BTreeMap::from([
            (
                "/repos/NeuralNomadsAI/CodeNomad/releases?per_page=100&page=1".into(),
                ("200 OK", serde_json::to_vec(&page1).unwrap()),
            ),
            (
                "/repos/NeuralNomadsAI/CodeNomad/releases?per_page=100&page=2".into(),
                ("200 OK", serde_json::to_vec(&page2).unwrap()),
            ),
        ]);
        let base_url = start_mock_server(routes).await;
        let found = fetch_release_candidate_with_policy(
            &base_url,
            "NeuralNomadsAI/CodeNomad",
            "1.2.1-alpha-20261202-b4e646c6",
            UpdateFeed::Alpha,
            true,
        )
        .await
        .expect("desktop alpha pagination succeeds")
        .expect("rune-v1.2.1 discovered on page 2");
        assert_eq!(found.candidate.tag, "rune-v1.2.1");
        assert_eq!(found.candidate.version, "1.2.1");
        assert!(found.candidate.preview_ordering.is_some());
    });
}

#[test]
fn macos_updater_bridge_accepts_renamed_binary_and_migrates_bundle_name() {
    let root = temp_dir("macos-rename-bridge");
    let current = root.join("CodeNomad Rune.app");
    fs::create_dir_all(current.join("Contents/MacOS")).unwrap();
    fs::write(current.join("Contents/Info.plist"), b"old-plist").unwrap();
    fs::write(current.join("Contents/MacOS/codenomad-rune"), b"old").unwrap();

    let staged = root.join("staged/CodeNomad.app");
    fs::create_dir_all(staged.join("Contents/MacOS")).unwrap();
    fs::write(staged.join("Contents/Info.plist"), b"new-plist").unwrap();
    fs::write(staged.join("Contents/MacOS/codenomad"), b"new-app").unwrap();
    fs::write(staged.join("Contents/MacOS/codenomad-rs"), b"new-srv").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        for bin in ["Contents/MacOS/codenomad", "Contents/MacOS/codenomad-rs"] {
            fs::set_permissions(staged.join(bin), fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    super::stage::validate_macos_install_bundle(&staged)
        .expect("renamed Contents/MacOS/codenomad bundle must validate");

    let target = root.join("CodeNomad.app");
    let activated = super::archive::swap_or_rename_directory_atomically(&staged, &current, &target)
        .expect("rename swap succeeds when CodeNomad.app is free");
    assert_eq!(activated, target);
    assert!(!current.exists());
    assert_eq!(
        fs::read(target.join("Contents/MacOS/codenomad")).unwrap(),
        b"new-app"
    );

    // When CodeNomad.app already exists, keep replacing current in place without clobbering it.
    let current2 = root.join("CodeNomad Rune.app");
    fs::create_dir_all(current2.join("Contents/MacOS")).unwrap();
    fs::write(current2.join("Contents/MacOS/codenomad-rune"), b"old2").unwrap();
    let staged2 = root.join("staged2/CodeNomad.app");
    fs::create_dir_all(staged2.join("Contents/MacOS")).unwrap();
    fs::write(staged2.join("Contents/MacOS/codenomad"), b"new2").unwrap();
    let activated2 =
        super::archive::swap_or_rename_directory_atomically(&staged2, &current2, &target)
            .expect("falls back to in-place swap when target already exists");
    assert_eq!(activated2, current2);
    assert_eq!(
        fs::read(current2.join("Contents/MacOS/codenomad")).unwrap(),
        b"new2"
    );
    assert_eq!(
        fs::read(target.join("Contents/MacOS/codenomad")).unwrap(),
        b"new-app"
    );
}

#[test]
fn android_apk_urls_accept_both_codenomad_and_legacy_rune_names() {
    let candidate = super::ReleaseCandidate {
        tag: "v2.0.0".into(),
        version: "2.0.0".into(),
        preview_ordering: None,
    };
    let urls = candidate
        .android_apk_urls("NeuralNomadsAI/CodeNomad")
        .unwrap();
    assert_eq!(
        urls[0].as_str(),
        "https://github.com/NeuralNomadsAI/CodeNomad/releases/download/v2.0.0/CodeNomad-android-arm64-2.0.0.apk"
    );
    assert_eq!(
        urls[1].as_str(),
        "https://github.com/NeuralNomadsAI/CodeNomad/releases/download/v2.0.0/CodeNomad-Rune-android-arm64-2.0.0.apk"
    );
}
