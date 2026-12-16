//! Desktop device-speech engine preference (`choice.json`) and Hex readiness probe.
#[cfg(not(target_arch = "wasm32"))]
use crate::platform::{
    self,
    speech::{
        DictationRoute,
        hex::prepare::{
            HexCapabilitiesState, HexPlan, HexPrepareError, HexPrepareEvent, HexPreparePhase,
            inspect_capabilities,
        },
        update_cached_dictation_route,
    },
};
#[cfg(not(target_arch = "wasm32"))]
use codenomad_client::{Receiver, Sender, bounded};
#[cfg(not(target_arch = "wasm32"))]
use rune::Waker;
#[cfg(not(target_arch = "wasm32"))]
use std::{
    collections::hash_map::RandomState,
    fs::{self, File, OpenOptions},
    hash::{BuildHasher, Hasher},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[cfg(not(target_arch = "wasm32"))]
const LOCK_FILENAME: &str = "choices.lock";
#[cfg(not(target_arch = "wasm32"))]
const LOCK_STALE: Duration = Duration::from_secs(15);
#[cfg(not(target_arch = "wasm32"))]
const MAX_CHOICE_BYTES: u64 = 257;
#[cfg(all(test, not(target_arch = "wasm32")))]
const MAX_RECEIPT_BYTES: u64 = 4096;

// Hex device engine is desktop-only; Api remains shared across web and desktop.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::settings) enum DeviceEngine {
    Api,
    Hex,
}

impl Default for DeviceEngine {
    fn default() -> Self {
        Self::Api
    }
}

impl DeviceEngine {
    #[cfg(not(target_arch = "wasm32"))]
    fn as_str(self) -> &'static str {
        match self {
            Self::Api => "api",
            Self::Hex => "hex",
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "api" => Some(Self::Api),
            "hex" => Some(Self::Hex),
            _ => None,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
enum DeviceReply {
    Loaded {
        pref: Result<ChoicePreference, ()>,
        hex: HexCapabilitiesState,
    },
    Selected {
        engine: DeviceEngine,
        result: Result<String, Option<ChoicePreference>>,
        hex: HexCapabilitiesState,
    },
}

// Reading and selecting states are used on desktop native builds.
#[allow(dead_code)]
#[derive(Default)]
pub(in crate::settings) struct DeviceSpeech {
    pub(super) loaded: bool,
    pub(super) reading: bool,
    pub(super) read_failed: bool,
    pub(super) selecting: bool,
    pub(super) engine: DeviceEngine,
    #[cfg(not(target_arch = "wasm32"))]
    revision: String,
    pub(super) hex_ready: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) hex_state: Option<HexCapabilitiesState>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) prepare_phase: Option<HexPreparePhase>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) prepare_error: Option<HexPrepareError>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) resume_prepare: bool,
    pub(super) save_failed: bool,
    #[cfg(not(target_arch = "wasm32"))]
    flight: Option<Receiver<DeviceReply>>,
    #[cfg(not(target_arch = "wasm32"))]
    prepare_cancel: Option<Sender<()>>,
    #[cfg(not(target_arch = "wasm32"))]
    prepare_events: Option<Receiver<HexPrepareEvent>>,
}

impl Clone for DeviceSpeech {
    fn clone(&self) -> Self {
        Self {
            loaded: self.loaded,
            reading: false,
            read_failed: self.read_failed,
            selecting: false,
            engine: self.engine,
            #[cfg(not(target_arch = "wasm32"))]
            revision: self.revision.clone(),
            hex_ready: self.hex_ready,
            #[cfg(not(target_arch = "wasm32"))]
            hex_state: self.hex_state.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            prepare_phase: None,
            #[cfg(not(target_arch = "wasm32"))]
            prepare_error: self.prepare_error,
            #[cfg(not(target_arch = "wasm32"))]
            resume_prepare: self.resume_prepare,
            save_failed: self.save_failed,
            #[cfg(not(target_arch = "wasm32"))]
            flight: None,
            #[cfg(not(target_arch = "wasm32"))]
            prepare_cancel: None,
            #[cfg(not(target_arch = "wasm32"))]
            prepare_events: None,
        }
    }
}

impl DeviceSpeech {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn busy(&self) -> bool {
        self.reading || self.selecting || self.prepare_phase.is_some()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn can_change(&self) -> bool {
        // An unknown engine still has a valid revision for an explicit replacement.
        self.loaded && !self.busy() && (!self.read_failed || !self.revision.is_empty())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn can_select(&self, engine: DeviceEngine) -> bool {
        self.can_change()
            && (self.read_failed || self.engine != engine)
            && (engine != DeviceEngine::Hex || self.hex_ready)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn apply_preference(&mut self, pref: Option<ChoicePreference>) {
        let engine = pref.as_ref().and_then(|p| p.engine);
        self.read_failed = engine.is_none();
        if let Some(engine) = engine {
            self.engine = engine;
        }
        self.revision = pref.map(|p| p.revision).unwrap_or_default();
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn hex_plan(&self) -> Option<&HexPlan> {
        match self.hex_state.as_ref()? {
            HexCapabilitiesState::NeedsPreparation(plan) => Some(plan),
            _ => None,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn hex_label_key(&self) -> &'static str {
        if !platform::speech::microphone_available() {
            return "settings.speech.device.hexUnavailable";
        }
        match self.hex_state.as_ref() {
            Some(HexCapabilitiesState::Ready) => "settings.speech.device.hex",
            Some(HexCapabilitiesState::NeedsPreparation(_)) => {
                "settings.speech.device.hexNeedsPreparation"
            }
            _ => {
                if self.hex_ready {
                    "settings.speech.device.hex"
                } else {
                    "settings.speech.device.hexUnavailable"
                }
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn sync_route_cache(&self) {
        let route = if self.read_failed {
            DictationRoute::PreferenceUnavailable
        } else {
            match self.engine {
                DeviceEngine::Api => DictationRoute::Api,
                DeviceEngine::Hex if self.hex_ready => DictationRoute::HexReady,
                DeviceEngine::Hex => DictationRoute::HexNotReady,
            }
        };
        update_cached_dictation_route(route);
    }

    pub(super) fn close(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let was_preparing = self.prepare_phase.is_some()
                || self.prepare_cancel.is_some()
                || self.prepare_events.is_some();
            if let Some(cancel) = self.prepare_cancel.take() {
                let _ = cancel.try_send(());
                cancel.close();
            }
            if was_preparing {
                self.resume_prepare = true;
                self.prepare_error = None;
            }
            self.prepare_events = None;
            self.prepare_phase = None;
            if self.reading {
                self.flight = None;
                self.reading = false;
            }
            self.loaded = false;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn refresh(&mut self, wake: &Waker) -> bool {
        if self.reading || self.selecting || self.prepare_phase.is_some() {
            return false;
        }
        self.reading = true;
        let (tx, rx) = bounded(1);
        self.flight = Some(rx);
        let wake = wake.clone();
        platform::spawn(async move {
            let reply = tokio::task::spawn_blocking(|| {
                let pref = match choice_file_path() {
                    Some(path) => read_choice_preference(&path).map_err(|_| ()),
                    None => Ok(ChoicePreference {
                        engine: Some(DeviceEngine::Api),
                        revision: String::new(),
                    }),
                };
                reconcile_hex_service(pref.as_ref().ok().and_then(|p| p.engine));
                let hex = hex_cache_root()
                    .map(|root| inspect_capabilities(&root))
                    .unwrap_or(HexCapabilitiesState::Unavailable);
                DeviceReply::Loaded { pref, hex }
            })
            .await
            .unwrap_or(DeviceReply::Loaded {
                pref: Err(()),
                hex: HexCapabilitiesState::Unavailable,
            });
            if tx.send(reply).await.is_ok() {
                wake();
            }
        });
        true
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn poll(&mut self, wake: &Waker, active: bool) -> bool {
        let mut changed = false;

        if let Some(rx) = &self.flight {
            match rx.try_recv() {
                Ok(DeviceReply::Loaded { pref, hex }) => {
                    self.flight = None;
                    self.reading = false;
                    self.loaded = true;
                    self.hex_ready = matches!(hex, HexCapabilitiesState::Ready);
                    self.hex_state = Some(hex);
                    self.apply_preference(pref.ok());
                    self.sync_route_cache();
                    changed = true;
                }
                Ok(DeviceReply::Selected {
                    engine,
                    result,
                    hex,
                }) => {
                    self.flight = None;
                    self.selecting = false;
                    self.hex_ready = matches!(hex, HexCapabilitiesState::Ready);
                    self.hex_state = Some(hex);
                    match result {
                        Ok(new_revision) => {
                            self.engine = engine;
                            self.revision = new_revision;
                            self.read_failed = false;
                            self.save_failed = false;
                        }
                        Err(refreshed) => {
                            self.apply_preference(refreshed);
                            self.save_failed = true;
                        }
                    }
                    self.sync_route_cache();
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Closed) => {
                    self.flight = None;
                    self.reading = false;
                    self.selecting = false;
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Empty) => {}
            }
        }

        let mut prepared_now = false;
        let mut settled_now = false;
        if let Some(rx) = &self.prepare_events {
            loop {
                match rx.try_recv() {
                    Ok(event) => {
                        changed = true;
                        match event {
                            HexPrepareEvent::Phase(phase) => {
                                if self.prepare_phase != Some(HexPreparePhase::Stopping)
                                    || phase == HexPreparePhase::Stopping
                                {
                                    self.prepare_phase = Some(phase);
                                }
                            }
                            HexPrepareEvent::Prepared => {
                                self.prepare_phase = None;
                                self.prepare_error = None;
                                self.resume_prepare = false;
                                self.hex_ready = true;
                                self.hex_state = Some(HexCapabilitiesState::Ready);
                                prepared_now = true;
                                settled_now = true;
                                break;
                            }
                            HexPrepareEvent::Cancelled => {
                                self.prepare_phase = None;
                                self.prepare_error = None;
                                self.resume_prepare = true;
                                settled_now = true;
                                break;
                            }
                            HexPrepareEvent::Error(err) => {
                                self.prepare_phase = None;
                                self.prepare_error = Some(err);
                                self.resume_prepare = true;
                                settled_now = true;
                                break;
                            }
                        }
                    }
                    Err(codenomad_client::TryRecvError::Empty) => break,
                    Err(codenomad_client::TryRecvError::Closed) => {
                        if !settled_now {
                            self.prepare_phase = None;
                            self.prepare_error = Some(HexPrepareError::Failed);
                            self.resume_prepare = true;
                            settled_now = true;
                            changed = true;
                        }
                        break;
                    }
                }
            }
        }
        if settled_now {
            self.prepare_cancel = None;
            self.prepare_events = None;
            if prepared_now {
                self.select(DeviceEngine::Hex, wake);
            } else {
                self.refresh(wake);
            }
        }

        if active && !self.loaded && !self.reading && self.flight.is_none() {
            changed |= self.refresh(wake);
        }

        changed
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn poll(&mut self, _wake: &rune::Waker, active: bool) -> bool {
        if active && !self.loaded {
            self.loaded = true;
            return true;
        }
        false
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn select(&mut self, engine: DeviceEngine, wake: &Waker) {
        if !self.can_select(engine) {
            return;
        }
        self.save_failed = false;
        self.prepare_error = None;
        let expected_rev = self.revision.clone();
        self.selecting = true;
        let (tx, rx) = bounded(1);
        self.flight = Some(rx);
        let wake = wake.clone();
        platform::spawn(async move {
            let reply = tokio::task::spawn_blocking(move || {
                let result = if let Some(choice_path) = choice_file_path() {
                    match write_choice_preference(&choice_path, engine, &expected_rev) {
                        Ok(rev) => Ok(rev),
                        Err(_) => Err(read_choice_preference(&choice_path).ok()),
                    }
                } else {
                    Ok(expected_rev)
                };
                reconcile_hex_service(effective_selected_engine(engine, &result));
                let hex = hex_cache_root()
                    .map(|root| inspect_capabilities(&root))
                    .unwrap_or(HexCapabilitiesState::Unavailable);
                DeviceReply::Selected {
                    engine,
                    result,
                    hex,
                }
            })
            .await
            .unwrap_or(DeviceReply::Selected {
                engine,
                result: Err(None),
                hex: HexCapabilitiesState::Unavailable,
            });
            if tx.send(reply).await.is_ok() {
                wake();
            }
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn start_prepare(&mut self, wake: &Waker) {
        if !self.can_change() {
            return;
        }
        let Some(plan_id) = self.hex_plan().map(|p| p.id.clone()) else {
            return;
        };
        let Some(root) = hex_cache_root() else {
            self.prepare_error = Some(HexPrepareError::Failed);
            return;
        };
        let (cancel_tx, cancel_rx) = bounded(1);
        let (ev_tx, ev_rx) = bounded(32);
        self.prepare_error = None;
        self.save_failed = false;
        self.prepare_phase = Some(HexPreparePhase::Starting);
        self.prepare_cancel = Some(cancel_tx);
        self.prepare_events = Some(ev_rx);
        let wake = wake.clone();
        platform::spawn(async move {
            platform::speech::hex::prepare::prepare(root, plan_id, cancel_rx, ev_tx, wake).await;
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn cancel_prepare(&mut self) {
        if self.prepare_phase.is_none() || self.prepare_phase == Some(HexPreparePhase::Stopping) {
            return;
        }
        self.prepare_phase = Some(HexPreparePhase::Stopping);
        if let Some(cancel) = self.prepare_cancel.take() {
            let _ = cancel.try_send(());
            cancel.close();
        }
    }

    #[cfg(test)]
    pub(super) fn fixture_hex_ready(&mut self) {
        self.loaded = true;
        self.read_failed = false;
        self.engine = DeviceEngine::Hex;
        self.hex_ready = true;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.hex_state = Some(HexCapabilitiesState::Ready);
        }
        self.save_failed = false;
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn effective_selected_engine(
    requested: DeviceEngine,
    result: &Result<String, Option<ChoicePreference>>,
) -> Option<DeviceEngine> {
    match result {
        Ok(_) => Some(requested),
        Err(Some(refreshed)) => refreshed.engine,
        Err(None) => None,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn reconcile_hex_service_with(
    engine: Option<DeviceEngine>,
    retire: impl FnOnce(),
    keep: impl FnOnce(),
) {
    match engine {
        Some(DeviceEngine::Api) => retire(),
        Some(DeviceEngine::Hex) => keep(),
        None => {}
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn reconcile_hex_service(engine: Option<DeviceEngine>) {
    reconcile_hex_service_with(
        engine,
        platform::speech::hex::retire_service_if_idle,
        platform::speech::hex::cancel_service_retire,
    );
}

#[cfg(not(target_arch = "wasm32"))]
use platform::speech::hex::manifest::default_hex_cache_root as hex_cache_root;
#[cfg(not(target_arch = "wasm32"))]
pub(super) use platform::speech::hex::manifest::desktop_user_data_base as user_data_base;

#[cfg(not(target_arch = "wasm32"))]
fn choice_file_path() -> Option<PathBuf> {
    Some(user_data_base()?.join("device-speech").join("choice.json"))
}

#[cfg(all(test, any(windows, target_os = "linux", target_os = "macos")))]
#[test]
fn dictation_paths_require_a_usable_root() {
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

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, PartialEq, Eq)]
struct ChoicePreference {
    engine: Option<DeviceEngine>,
    revision: String,
}

#[cfg(not(target_arch = "wasm32"))]
fn valid_revision_id(revision: &str) -> bool {
    revision.len() == 36
        && revision
            .bytes()
            .all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9' | b'-'))
}

#[cfg(not(target_arch = "wasm32"))]
fn generate_uuid_v4() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let mix = |salt: u64| -> u64 {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(salt);
        hasher.write_u32(std::process::id());
        hasher.write_u128(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
        );
        hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
        hasher.finish()
    };
    let hi = mix(0x9e37_79b9_7f4a_7c15);
    let lo = mix(0xbf58_476d_1ce4_e5b9);
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&hi.to_le_bytes());
    bytes[8..].copy_from_slice(&lo.to_le_bytes());
    // RFC 4122 version 4 and variant 10xx.
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

#[cfg(not(target_arch = "wasm32"))]
struct SelectionLock {
    path: PathBuf,
    token: String,
}

#[cfg(not(target_arch = "wasm32"))]
impl SelectionLock {
    fn acquire(directory: &Path, now: SystemTime) -> std::io::Result<Self> {
        match Self::try_acquire(directory, now)? {
            Some(lock) => Ok(lock),
            None => Self::try_acquire(directory, now)?
                .ok_or_else(|| std::io::Error::new(ErrorKind::WouldBlock, "selection lock busy")),
        }
    }

    fn try_acquire(directory: &Path, now: SystemTime) -> std::io::Result<Option<Self>> {
        let path = directory.join(LOCK_FILENAME);
        let token = generate_uuid_v4();
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&path) {
            Ok(mut handle) => {
                let content =
                    serde_json::json!({ "pid": std::process::id(), "token": token }).to_string();
                handle.write_all(content.as_bytes())?;
                return Ok(Some(Self { path, token }));
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
        let modified = match fs::metadata(&path).and_then(|m| m.modified()) {
            Ok(modified) => modified,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };
        if now.duration_since(modified).unwrap_or_default() <= LOCK_STALE {
            return Err(std::io::Error::new(
                ErrorKind::WouldBlock,
                "selection lock held",
            ));
        }
        let Ok(observed) = fs::read(&path) else {
            return Ok(None);
        };
        let stale_path = directory.join(format!("{LOCK_FILENAME}.stale-{}", generate_uuid_v4()));
        if fs::rename(&path, &stale_path).is_ok() {
            if fs::read(&stale_path).ok().as_deref() == Some(observed.as_slice()) {
                let _ = fs::remove_file(&stale_path);
            } else {
                // Another holder replaced the lock between read and rename: restore it.
                let _ = fs::rename(&stale_path, &path);
                return Err(std::io::Error::new(
                    ErrorKind::WouldBlock,
                    "selection lock replaced",
                ));
            }
        }
        Ok(None)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for SelectionLock {
    fn drop(&mut self) {
        if let Ok(raw) = fs::read_to_string(&self.path)
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
            && val.get("token").and_then(serde_json::Value::as_str) == Some(self.token.as_str())
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn read_choice_preference(path: &Path) -> std::io::Result<ChoicePreference> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Ok(ChoicePreference {
                engine: Some(DeviceEngine::Api),
                revision: String::new(),
            });
        }
        Err(err) => return Err(err),
    };
    let mut bytes = Vec::new();
    file.take(MAX_CHOICE_BYTES).read_to_end(&mut bytes)?;
    if bytes.len() as u64 == MAX_CHOICE_BYTES {
        return Err(std::io::Error::new(
            ErrorKind::InvalidData,
            "choice preference oversized",
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|err| std::io::Error::new(ErrorKind::InvalidData, err))?;
    let version_ok = value.get("version").and_then(serde_json::Value::as_u64) == Some(1);
    let revision = value
        .get("revision")
        .and_then(serde_json::Value::as_str)
        .filter(|rev| valid_revision_id(rev))
        .ok_or_else(|| std::io::Error::new(ErrorKind::InvalidData, "invalid revision"))?;
    let engine_str = value
        .get("engine")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| std::io::Error::new(ErrorKind::InvalidData, "missing engine"))?;
    if !version_ok {
        return Err(std::io::Error::new(
            ErrorKind::InvalidData,
            "invalid choice version",
        ));
    }
    Ok(ChoicePreference {
        engine: DeviceEngine::parse(engine_str),
        revision: revision.to_owned(),
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn write_choice_preference(
    path: &Path,
    engine: DeviceEngine,
    expected_revision: &str,
) -> std::io::Result<String> {
    let directory = path
        .parent()
        .ok_or_else(|| std::io::Error::new(ErrorKind::InvalidInput, "missing parent directory"))?;
    fs::create_dir_all(directory)?;
    let _lock = SelectionLock::acquire(directory, SystemTime::now())?;
    let current = read_choice_preference(path)?;
    if current.revision != expected_revision {
        return Err(std::io::Error::new(
            ErrorKind::AlreadyExists,
            "choice revision changed concurrently",
        ));
    }
    let revision = generate_uuid_v4();
    let body = serde_json::json!({
        "version": 1,
        "engine": engine.as_str(),
        "revision": revision,
    });
    let payload = serde_json::to_vec(&body).map_err(std::io::Error::other)?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("choice.json");
    let tmp = directory.join(format!("{file_name}.{revision}.tmp"));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let write_result = (|| -> std::io::Result<()> {
        let mut file = opts.open(&tmp)?;
        file.write_all(&payload)?;
        file.flush()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(revision)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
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

#[cfg(all(test, not(target_arch = "wasm32")))]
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
#[cfg(all(test, not(target_arch = "wasm32")))]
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

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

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
        assert!(device.read_failed);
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
        use platform::speech::hex::manifest::{HEX_VERSION, SILERO_VAD, current_platform_tag};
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
}
