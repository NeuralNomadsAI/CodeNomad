use super::{
    DeviceEngine, DeviceReply, DeviceSpeech,
    choice::{
        ChoicePreference, SelectionLock, generate_uuid_v4, read_choice_preference,
        valid_revision_id, write_choice_preference,
    },
    runtime::{effective_selected_engine, reconcile_hex_service_with},
};
use crate::platform::{
    self,
    speech::hex::prepare::{HexCapabilitiesState, HexPlan, HexPreparePhase},
};
use codenomad_client::bounded;
use rune::Waker;
use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    time::SystemTime,
};

const MAX_RECEIPT_BYTES: u64 = 4096;

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn dictation_paths_require_a_usable_root() {
    use super::choice::choice_file_path;
    use crate::platform::speech::hex::manifest::default_hex_cache_root as hex_cache_root;

    const CHILD: &str = "CODENOMAD_TEST_EMPTY_SPEECH_ROOTS";
    if std::env::var_os(CHILD).is_some() {
        assert_eq!((choice_file_path(), hex_cache_root()), (None, None));
        return;
    }

    // Isolate the environment from parallel tests.
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut child, 0x0800_0000);
    let result = child
        .arg("dictation_paths_require_a_usable_root")
        .env(CHILD, "1")
        .env("APPDATA", "")
        .env("LOCALAPPDATA", "")
        .env("USERPROFILE", "")
        .env("HOME", "")
        .env("XDG_CONFIG_HOME", "relative")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
}

fn current_hex_platform_dir() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some("win32-x64"),
        ("windows", "aarch64") => Some("win32-arm64"),
        ("macos", "x86_64") => Some("darwin-x64"),
        ("macos", "aarch64") => Some("darwin-arm64"),
        ("linux", "x86_64") => Some("linux-x64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        _ => None,
    }
}

fn is_valid_ready_receipt(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut bytes = Vec::new();
    if file
        .take(MAX_RECEIPT_BYTES)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 == MAX_RECEIPT_BYTES
    {
        return false;
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    value
        .get("plan")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|plan| {
            plan.len() == 64 && plan.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// Checks only `<root>/hex-<version>/<os>-<arch>/ready.json` matching `desktop-speech/hex-cache.mjs`.
fn has_ready_receipt(root: &Path) -> bool {
    let Some(platform_dir) = current_hex_platform_dir() else {
        return false;
    };
    let Ok(entries) = fs::read_dir(root) else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.starts_with("hex-") {
            continue;
        }
        let version_dir = entry.path();
        if !version_dir.is_dir() {
            continue;
        }
        let receipt_path = version_dir.join(platform_dir).join("ready.json");
        if receipt_path.is_file() && is_valid_ready_receipt(&receipt_path) {
            return true;
        }
    }
    false
}

#[cfg(not(mobile))]
#[test]
fn audit_prefs_voice_unknown_saved_engine_can_be_replaced_explicitly() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("choice.json");
    let choice = serde_json::json!({
        "version": 1, "engine": "retired", "revision": generate_uuid_v4()
    });
    fs::write(&path, choice.to_string()).unwrap();
    let (tx, rx) = bounded(1);
    let mut device = DeviceSpeech {
        reading: true,
        flight: Some(rx),
        ..Default::default()
    };
    tx.try_send(DeviceReply::Loaded {
        pref: read_choice_preference(&path).map_err(|_| ()),
        hex: HexCapabilitiesState::Unavailable,
    })
    .unwrap();
    let wake: Waker = std::sync::Arc::new(|| {});
    device.poll(&wake, false);
    assert!(
        device.can_change(),
        "the engine picker is disabled even for API"
    );
    assert!(device.must_choose());
    assert!(device.can_select(DeviceEngine::Api));
    write_choice_preference(&path, DeviceEngine::Api, &device.revision).unwrap();
    assert_eq!(
        read_choice_preference(&path).unwrap().engine,
        Some(DeviceEngine::Api)
    );
}

#[cfg(not(mobile))]
#[test]
fn audit_prefs_voice_hex_resume_discloses_bytes_for_a_discarded_full_partial() {
    use platform::speech::hex::{
        manifest::{HEX_VERSION, SILERO_VAD, current_platform_tag},
        prepare::inspect_capabilities,
    };
    if current_platform_tag().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let models = dir.path().join(format!("hex-{HEX_VERSION}/models"));
    fs::create_dir_all(&models).unwrap();
    File::create(models.join(format!("{}.part", SILERO_VAD.filename)))
        .unwrap()
        .set_len(SILERO_VAD.bytes)
        .unwrap();
    let HexCapabilitiesState::NeedsPreparation(plan) = inspect_capabilities(dir.path()) else {
        panic!("expected an activation plan");
    };
    let vad = plan
        .missing
        .iter()
        .find(|p| p.component == platform::speech::hex::prepare::HexComponent::Vad)
        .unwrap();
    assert_eq!(vad.download_bytes, SILERO_VAD.bytes);
}

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "codenomad-device-speech-{label}-{}",
        generate_uuid_v4()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn uuid_v4_matches_electron_and_tauri_revision_contract() {
    for _ in 0..8 {
        let id = generate_uuid_v4();
        assert_eq!(id.len(), 36);
        assert!(valid_revision_id(&id));
        let bytes = id.as_bytes();
        assert_eq!(bytes[8], b'-');
        assert_eq!(bytes[13], b'-');
        assert_eq!(bytes[14], b'4');
        assert_eq!(bytes[18], b'-');
        assert!(matches!(bytes[19], b'8' | b'9' | b'a' | b'b'));
        assert_eq!(bytes[23], b'-');
    }
}

#[test]
fn choice_preference_round_trips_with_uuid_revision_lock_and_conflict_guard() {
    let dir = temp_dir("choice");
    let path = dir.join("choice.json");

    let initial = read_choice_preference(&path).unwrap();
    assert_eq!(initial.engine, Some(DeviceEngine::Api));
    assert!(initial.revision.is_empty());

    let rev1 = write_choice_preference(&path, DeviceEngine::Hex, "").unwrap();
    assert!(valid_revision_id(&rev1));
    let loaded = read_choice_preference(&path).unwrap();
    assert_eq!(loaded.engine, Some(DeviceEngine::Hex));
    assert_eq!(loaded.revision, rev1);

    // Stale revision must be refused without clobbering.
    let err = write_choice_preference(&path, DeviceEngine::Api, "").unwrap_err();
    assert_eq!(err.kind(), ErrorKind::AlreadyExists);
    assert_eq!(
        read_choice_preference(&path).unwrap().engine,
        Some(DeviceEngine::Hex)
    );

    // Active SelectionLock blocks concurrent writes cleanly.
    let lock = SelectionLock::acquire(&dir, SystemTime::now()).unwrap();
    let busy = write_choice_preference(&path, DeviceEngine::Api, &rev1).unwrap_err();
    assert_eq!(busy.kind(), ErrorKind::WouldBlock);
    drop(lock);

    let rev2 = write_choice_preference(&path, DeviceEngine::Api, &rev1).unwrap();
    assert_ne!(rev1, rev2);
    assert_eq!(
        read_choice_preference(&path).unwrap().engine,
        Some(DeviceEngine::Api)
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn has_ready_receipt_requires_exact_hex_version_platform_layout_and_valid_plan() {
    let dir = temp_dir("hex-receipt");
    let platform_dir = current_hex_platform_dir().expect("supported test target");

    // Stray ready.json outside hex-<version>/<os>-<arch>/ must be ignored.
    fs::write(
        dir.join("ready.json"),
        r#"{"plan":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#,
    )
    .unwrap();
    assert!(!has_ready_receipt(&dir));

    let engine_dir = dir.join("hex-0.9.0").join(platform_dir);
    fs::create_dir_all(&engine_dir).unwrap();
    // Malformed or short plan must be rejected.
    fs::write(engine_dir.join("ready.json"), r#"{"plan":"short"}"#).unwrap();
    assert!(!has_ready_receipt(&dir));

    // Valid 64-hex SHA-256 plan in exact layout is accepted.
    fs::write(
        engine_dir.join("ready.json"),
        r#"{"plan":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
    )
    .unwrap();
    assert!(has_ready_receipt(&dir));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn close_cancels_prepare_marks_resume_and_invalidates_loaded_snapshot() {
    let (cancel_tx, cancel_rx) = bounded(1);
    let (_ev_tx, ev_rx) = bounded(4);
    let (_flight_tx, flight_rx) = bounded(1);
    let mut device = DeviceSpeech {
        loaded: true,
        reading: true,
        prepare_phase: Some(HexPreparePhase::Downloading {
            downloaded_bytes: 1024,
            total_bytes: 4096,
        }),
        prepare_cancel: Some(cancel_tx),
        prepare_events: Some(ev_rx),
        flight: Some(flight_rx),
        ..DeviceSpeech::default()
    };

    device.close();

    assert!(cancel_rx.is_closed());
    assert!(device.prepare_phase.is_none());
    assert!(device.prepare_events.is_none());
    assert!(device.resume_prepare);
    assert!(!device.loaded);
    assert!(!device.reading);
    assert!(device.flight.is_none());

    // An in-flight engine selection write must not be dropped by close().
    let (_sel_tx, sel_rx) = bounded(1);
    device.loaded = true;
    device.selecting = true;
    device.flight = Some(sel_rx);
    device.close();
    assert!(!device.loaded);
    assert!(device.selecting);
    assert!(device.flight.is_some());
}

#[test]
fn cancel_prepare_then_close_preserves_resume_state_and_reloads_fresh_plan() {
    let (cancel_tx, cancel_rx) = bounded(1);
    let (_ev_tx, ev_rx) = bounded(4);
    let mut device = DeviceSpeech {
        loaded: true,
        prepare_phase: Some(HexPreparePhase::Downloading {
            downloaded_bytes: 512,
            total_bytes: 4096,
        }),
        prepare_cancel: Some(cancel_tx),
        prepare_events: Some(ev_rx),
        ..DeviceSpeech::default()
    };

    // Clicking Cancel takes prepare_cancel and enters Stopping.
    device.cancel_prepare();
    assert_eq!(device.prepare_phase, Some(HexPreparePhase::Stopping));
    assert!(device.prepare_cancel.is_none());
    assert!(cancel_rx.try_recv().is_ok());
    assert!(cancel_rx.is_closed());

    // Leaving the Voice section before Cancelled arrives must still mark resume_prepare
    // and invalidate loaded so reopening reloads a fresh HexPlan and resumes cleanly.
    device.close();
    assert!(device.resume_prepare);
    assert!(device.prepare_phase.is_none());
    assert!(device.prepare_events.is_none());
    assert!(device.prepare_error.is_none());
    assert!(!device.loaded);

    // Returning to the section delivers a refreshed NeedsPreparation plan ready to resume.
    let fresh_plan = HexPlan {
        id: "fresh-plan-after-cancel".into(),
        missing: vec![platform::speech::hex::prepare::HexPlanPart {
            component: platform::speech::hex::prepare::HexComponent::Vad,
            download_bytes: 2048,
        }],
    };
    let (flight_tx, flight_rx) = bounded(1);
    device.reading = true;
    device.flight = Some(flight_rx);
    flight_tx
        .try_send(DeviceReply::Loaded {
            pref: Ok(ChoicePreference {
                engine: Some(DeviceEngine::Api),
                revision: String::new(),
            }),
            hex: HexCapabilitiesState::NeedsPreparation(fresh_plan.clone()),
        })
        .unwrap();
    let wake: Waker = std::sync::Arc::new(|| {});
    assert!(device.poll(&wake, true));
    assert!(device.loaded);
    assert!(device.resume_prepare);
    assert!(device.can_change());
    assert_eq!(
        device.hex_plan().map(|p| p.id.as_str()),
        Some(fresh_plan.id.as_str())
    );
}

#[test]
fn reconcile_hex_service_covers_select_conflict_and_reload_paths() {
    let run = |engine: Option<DeviceEngine>| {
        let mut retired = false;
        let mut kept = false;
        reconcile_hex_service_with(engine, || retired = true, || kept = true);
        (retired, kept)
    };

    // Normal select to API -> retire when idle; select to Hex -> keep warm.
    assert_eq!(
        run(effective_selected_engine(
            DeviceEngine::Api,
            &Ok("rev-1".into())
        )),
        (true, false)
    );
    assert_eq!(
        run(effective_selected_engine(
            DeviceEngine::Hex,
            &Ok("rev-2".into())
        )),
        (false, true)
    );

    // Revision conflict while selecting Hex where disk holds API -> retire when idle.
    let conflict_api = Err(Some(ChoicePreference {
        engine: Some(DeviceEngine::Api),
        revision: "rev-other".into(),
    }));
    assert_eq!(
        run(effective_selected_engine(DeviceEngine::Hex, &conflict_api)),
        (true, false)
    );

    // Revision conflict where disk holds Hex -> keep warm.
    let conflict_hex = Err(Some(ChoicePreference {
        engine: Some(DeviceEngine::Hex),
        revision: "rev-other".into(),
    }));
    assert_eq!(
        run(effective_selected_engine(DeviceEngine::Api, &conflict_hex)),
        (false, true)
    );

    // Unreadable / unknown preference -> fail closed without retiring or keeping.
    assert_eq!(
        run(effective_selected_engine(DeviceEngine::Api, &Err(None))),
        (false, false)
    );
    assert_eq!(run(None), (false, false));

    // Reload path: confirmed API retires; confirmed Hex keeps warm.
    assert_eq!(run(Some(DeviceEngine::Api)), (true, false));
    assert_eq!(run(Some(DeviceEngine::Hex)), (false, true));
}
