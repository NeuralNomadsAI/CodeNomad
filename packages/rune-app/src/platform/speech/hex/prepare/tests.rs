use std::{
    fs::{self, OpenOptions},
    path::PathBuf,
};

use codenomad_client::{Wake, speech::sha256_bytes_hex};

use super::super::manifest::{
    ArtifactSpec, HEX_VERSION, SILERO_VAD, current_platform_tag, receipt_matches,
};
use super::inspect::{PartInspection, partial_path};
use super::pipeline::{prepare_existing_parts, publish_downloaded_part};
use super::storage::acquire_cache_lock;
use super::{
    HexCapabilitiesState, HexComponent, HexPrepareEvent, HexPreparePhase, allowed_artifact_url,
    inspect_capabilities, is_cancelled, normalize_lock_spelling, prepare,
};

#[test]
fn allowed_artifact_url_enforces_https_and_exact_hosts() {
    let ok_hex = reqwest::Url::parse("https://anoma.ly/release/hex/files/abc/hex.exe").unwrap();
    assert!(allowed_artifact_url(&ok_hex, "anoma.ly"));

    let ok_hf = reqwest::Url::parse("https://cdn-lfs.hf.co/repos/model.gguf").unwrap();
    assert!(allowed_artifact_url(&ok_hf, "huggingface.co"));

    let bad_http = reqwest::Url::parse("http://anoma.ly/hex.exe").unwrap();
    assert!(!allowed_artifact_url(&bad_http, "anoma.ly"));

    let bad_host = reqwest::Url::parse("https://evil.example/hex.exe").unwrap();
    assert!(!allowed_artifact_url(&bad_host, "anoma.ly"));
    assert!(!allowed_artifact_url(&bad_host, "huggingface.co"));

    let bad_port = reqwest::Url::parse("https://anoma.ly:8443/hex.exe").unwrap();
    assert!(!allowed_artifact_url(&bad_port, "anoma.ly"));
}

#[test]
fn windows_lock_spelling_strips_verbatim_prefix_matching_node_realpath() {
    assert_eq!(
        normalize_lock_spelling(r"\\?\C:\Users\Admin\AppData\Local\CodeNomad\hex", true),
        r"c:\users\admin\appdata\local\codenomad\hex"
    );
    assert_eq!(
        normalize_lock_spelling(r"\\?\UNC\Server\Share\Hex", true),
        r"\\server\share\hex"
    );
    assert_eq!(
        normalize_lock_spelling("/Users/Alice/Library/Caches/CodeNomad/hex", false),
        "/Users/Alice/Library/Caches/CodeNomad/hex"
    );
}

#[test]
fn inspect_capabilities_reports_needs_preparation_with_partial_resume_offset() {
    let dir = std::env::temp_dir().join(format!(
        "rune-hex-inspect-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let state = inspect_capabilities(&dir);
    if current_platform_tag().is_some() {
        let HexCapabilitiesState::NeedsPreparation(plan) = state else {
            panic!("expected NeedsPreparation, got {state:?}");
        };
        assert_eq!(plan.missing.len(), 3);
        let initial_total = plan.total_bytes();
        assert!(initial_total > 700_000_000);

        // Simulate a 4096-byte partial VAD download and verify remaining bytes shrink.
        let models_dir = dir.join(format!("hex-{HEX_VERSION}")).join("models");
        fs::create_dir_all(&models_dir).unwrap();
        let vad_partial = partial_path(&models_dir.join(SILERO_VAD.filename));
        fs::write(&vad_partial, vec![0u8; 4096]).unwrap();

        let HexCapabilitiesState::NeedsPreparation(resumed) = inspect_capabilities(&dir) else {
            panic!("expected NeedsPreparation after partial write");
        };
        assert_eq!(resumed.total_bytes(), initial_total - 4096);
        assert_ne!(resumed.id, plan.id);
    } else {
        assert_eq!(state, HexCapabilitiesState::Unavailable);
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn is_cancelled_does_not_consume_pending_cancel_signal() {
    let (tx, rx) = codenomad_client::bounded(1);
    assert!(!is_cancelled(&rx));
    tx.try_send(()).unwrap();
    assert!(is_cancelled(&rx));
    assert!(is_cancelled(&rx));
    drop(tx);
    assert!(is_cancelled(&rx));
}

fn temp_test_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rune-hex-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn test_part(
    component: HexComponent,
    spec: ArtifactSpec,
    path: PathBuf,
    offset: u64,
    download_bytes: u64,
) -> PartInspection {
    PartInspection {
        component,
        spec,
        partial: partial_path(&path),
        path,
        ready: false,
        stamp: None,
        file_stamp: None,
        retained_stamp: None,
        offset,
        download_bytes,
    }
}

#[test]
fn cancel_during_verification_emits_cancelled_and_closes_file_handle() {
    let dir = temp_test_dir("cancel-verify");

    // 1. Mid-read cancellation closes the file handle before returning so immediate
    // remove + recreate (Windows Resume) succeeds.
    let mid_read_path = dir.join("chunked.bin");
    let mid_read_bytes = vec![0x5Au8; 640 * 1024];
    fs::write(&mid_read_path, &mid_read_bytes).unwrap();
    let mut checks = 0usize;
    let err = codenomad_client::speech::sha256_file_hex_cancellable(
        &mid_read_path,
        mid_read_bytes.len() as u64,
        || {
            checks += 1;
            checks >= 3
        },
    )
    .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::Interrupted);
    assert_eq!(checks, 3);
    fs::remove_file(&mid_read_path).unwrap();
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&mid_read_path)
        .unwrap();

    // 2. End-to-end prepare() cancelled upon entering Verifying emits Cancelled (not Error),
    // releases the cache lock, and leaves the verified file removable/recreatable immediately.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    if current_platform_tag().is_some() {
        let root = dir.join("cache");
        let models_dir = root.join(format!("hex-{HEX_VERSION}")).join("models");
        fs::create_dir_all(&models_dir).unwrap();
        let vad_path = models_dir.join(SILERO_VAD.filename);
        fs::write(&vad_path, vec![0xABu8; SILERO_VAD.bytes as usize]).unwrap();

        let HexCapabilitiesState::NeedsPreparation(plan) = inspect_capabilities(&root) else {
            panic!("expected NeedsPreparation");
        };
        let (cancel_tx, cancel_rx) = codenomad_client::bounded(1);
        let (events_tx, events_rx) = codenomad_client::bounded(16);
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<HexPrepareEvent>::new()));
        let wake_seen = seen.clone();
        let wake_rx = events_rx.clone();
        let wake_cancel = cancel_tx.clone();
        let wake: Wake = std::sync::Arc::new(move || {
            while let Ok(ev) = wake_rx.try_recv() {
                if matches!(ev, HexPrepareEvent::Phase(HexPreparePhase::Verifying)) {
                    let _ = wake_cancel.try_send(());
                }
                wake_seen.lock().unwrap().push(ev);
            }
        });

        rt.block_on(prepare(root.clone(), plan.id, cancel_rx, events_tx, wake));
        while let Ok(ev) = events_rx.try_recv() {
            seen.lock().unwrap().push(ev);
        }
        let events = seen.lock().unwrap().clone();
        assert!(
            events.contains(&HexPrepareEvent::Phase(HexPreparePhase::Verifying)),
            "expected Verifying phase, got {events:?}"
        );
        assert_eq!(
            events.last().copied(),
            Some(HexPrepareEvent::Cancelled),
            "expected terminal Cancelled event, got {events:?}"
        );
        // The model file can be replaced immediately. The next preparation can take the lock.
        fs::remove_file(&vad_path).unwrap();
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&vad_path)
            .unwrap();
        rt.block_on(acquire_cache_lock(&root))
            .expect("cache lock released after cancellation");
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cache_lock_waits_for_a_duplicate_but_never_takes_a_held_port() {
    let root = temp_test_dir("lock");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    rt.block_on(async {
        let lock = acquire_cache_lock(&root).await.unwrap();
        let duplicate = lock.try_clone().unwrap();
        drop(lock);
        let mut next = std::pin::pin!(acquire_cache_lock(&root));
        std::future::poll_fn(|cx| {
            assert!(next.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        drop(duplicate);
        let _held = next.await.expect("the duplicate has closed");
        assert_eq!(
            acquire_cache_lock(&root).await.unwrap_err(),
            super::HexPrepareError::Busy
        );
    });
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn prepare_existing_parts_computes_total_bytes_for_corrupt_artifact_and_full_size_partial() {
    let dir = temp_test_dir("prepass-totals");
    let engine_dir = dir.join("engine");
    fs::create_dir_all(&engine_dir).unwrap();

    let corrupt_bytes = vec![0x11u8; 4096];
    let full_partial_bytes = vec![0x22u8; 8192];
    let valid_bytes = vec![0x33u8; 2048];
    let valid_hash: &'static str = Box::leak(sha256_bytes_hex(&valid_bytes).into_boxed_str());

    let corrupt_spec = ArtifactSpec {
        filename: "corrupt.bin",
        bytes: corrupt_bytes.len() as u64,
        sha256: "0000000000000000000000000000000000000000000000000000000000000000",
        url: "https://anoma.ly/corrupt.bin",
    };
    let full_partial_spec = ArtifactSpec {
        filename: "full-partial.bin",
        bytes: full_partial_bytes.len() as u64,
        sha256: "1111111111111111111111111111111111111111111111111111111111111111",
        url: "https://anoma.ly/full-partial.bin",
    };
    let valid_spec = ArtifactSpec {
        filename: "valid.bin",
        bytes: valid_bytes.len() as u64,
        sha256: valid_hash,
        url: "https://anoma.ly/valid.bin",
    };

    let corrupt_path = dir.join(corrupt_spec.filename);
    fs::write(&corrupt_path, &corrupt_bytes).unwrap();

    let full_partial_path = dir.join(full_partial_spec.filename);
    fs::write(partial_path(&full_partial_path), &full_partial_bytes).unwrap();

    let valid_path = dir.join(valid_spec.filename);
    fs::write(&valid_path, &valid_bytes).unwrap();

    // Both the corrupt exact-size file and the full-size `.part` start with download_bytes = 0.
    let mut parts = vec![
        test_part(
            HexComponent::Model,
            corrupt_spec,
            corrupt_path.clone(),
            0,
            0,
        ),
        test_part(
            HexComponent::Vad,
            full_partial_spec,
            full_partial_path.clone(),
            full_partial_spec.bytes,
            0,
        ),
        test_part(HexComponent::Vad, valid_spec, valid_path.clone(), 0, 0),
    ];

    let (_cancel_tx, cancel_rx) = codenomad_client::bounded(1);
    let (events_tx, events_rx) = codenomad_client::bounded(16);
    let wake: Wake = std::sync::Arc::new(|| {});
    let mut stop_calls = 0usize;
    let mut corrupt_existed_on_stop = false;

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let total = rt
        .block_on(prepare_existing_parts(
            &mut parts,
            &engine_dir,
            &cancel_rx,
            &events_tx,
            &wake,
            || {
                stop_calls += 1;
                corrupt_existed_on_stop = corrupt_path.exists();
            },
        ))
        .unwrap();

    assert_eq!(total, corrupt_spec.bytes + full_partial_spec.bytes);
    assert_eq!(stop_calls, 1);
    assert!(
        corrupt_existed_on_stop,
        "stop_service must run before removing the corrupt artifact"
    );
    assert!(!corrupt_path.exists());
    assert_eq!(parts[0].download_bytes, corrupt_spec.bytes);
    assert!(!partial_path(&full_partial_path).exists());
    assert_eq!(parts[1].offset, 0);
    assert_eq!(parts[1].download_bytes, full_partial_spec.bytes);
    assert!(parts[2].ready);
    assert_eq!(parts[2].download_bytes, 0);
    assert!(receipt_matches(&valid_path, valid_spec).is_some());

    let mut emitted = Vec::new();
    while let Ok(ev) = events_rx.try_recv() {
        emitted.push(ev);
    }
    assert!(
        !emitted.iter().any(|ev| matches!(
            ev,
            HexPrepareEvent::Phase(HexPreparePhase::Downloading { .. })
        )),
        "pre-pass must not emit Downloading events, got {emitted:?}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn publish_downloaded_part_stops_service_before_renaming_partial() {
    let dir = temp_test_dir("publish-order");
    let engine_dir = dir.join("engine");
    fs::create_dir_all(&engine_dir).unwrap();

    let old_bytes = b"old-artifact-payload";
    let new_bytes = b"new-verified-artifact-payload";
    let new_hash: &'static str = Box::leak(sha256_bytes_hex(new_bytes).into_boxed_str());
    let spec = ArtifactSpec {
        filename: "artifact.gguf",
        bytes: new_bytes.len() as u64,
        sha256: new_hash,
        url: "https://anoma.ly/artifact.gguf",
    };
    let path = dir.join(spec.filename);
    let partial = partial_path(&path);
    fs::write(&path, old_bytes).unwrap();
    fs::write(&partial, new_bytes).unwrap();

    let part = test_part(HexComponent::Vad, spec, path.clone(), 0, spec.bytes);
    let mut stopped_before_rename = false;
    publish_downloaded_part(&part, &engine_dir, || {
        assert!(
            partial.exists(),
            "partial must still exist when stop_service runs"
        );
        assert_eq!(
            fs::read(&path).unwrap(),
            old_bytes,
            "existing artifact must not be replaced before stop_service runs"
        );
        stopped_before_rename = true;
    })
    .unwrap();

    assert!(stopped_before_rename);
    assert!(!partial.exists());
    assert_eq!(fs::read(&path).unwrap(), new_bytes);
    assert!(receipt_matches(&path, spec).is_some());

    let _ = fs::remove_dir_all(&dir);
}
