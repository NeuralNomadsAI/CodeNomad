//! Origin resolution, engine change epoch, and local conversation engine / consent storage.
use crate::{platform, settings::preferences::Preferences};
use codenomad_client::settings::speech::VoiceConversationEngine;
use std::sync::atomic::{AtomicU64, Ordering};

static ENGINE_CHANGE_EPOCH: AtomicU64 = AtomicU64::new(0);

pub(crate) fn engine_change_epoch() -> u64 {
    ENGINE_CHANGE_EPOCH.load(Ordering::Acquire)
}

pub(super) fn note_engine_changed() {
    ENGINE_CHANGE_EPOCH.fetch_add(1, Ordering::AcqRel);
}

pub(super) fn current_origin(prefs: &Preferences) -> Option<String> {
    if let Some(backend) = prefs.backend.as_ref() {
        let base = backend.base.trim().trim_end_matches('/');
        if !base.is_empty() {
            return Some(base.to_owned());
        }
    }
    platform::web_origin().and_then(|origin| {
        let trimmed = origin.trim().trim_end_matches('/');
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    })
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn read_local_conversation_engine(origin: &str) -> VoiceConversationEngine {
    let key = format!("codenomad:voice-conversation-engine:{origin}");
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|storage| storage.get_item(&key).ok().flatten())
        .and_then(|raw| VoiceConversationEngine::parse(Some(&raw)))
        .unwrap_or(VoiceConversationEngine::Classic)
}

#[cfg(target_arch = "wasm32")]
pub(super) fn write_local_conversation_engine(
    origin: &str,
    engine: VoiceConversationEngine,
) -> bool {
    let key = format!("codenomad:voice-conversation-engine:{origin}");
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .is_some_and(|storage| storage.set_item(&key, engine.as_str()).is_ok())
}

#[cfg(target_arch = "wasm32")]
fn consent_storage_key(origin: &str, engine: VoiceConversationEngine) -> String {
    let tuple = serde_json::json!([
        origin,
        engine.as_str(),
        codenomad_client::speech::LIVE_VOICE_NOTICE_VERSION
    ]);
    format!("codenomad:live-voice-consent:{tuple}")
}

#[cfg(target_arch = "wasm32")]
fn can_persist_consent_in_browser() -> bool {
    // Match Legacy `live-voice-consent.ts`: remote macOS WebKit stores are shared across profiles.
    let Some(window) = web_sys::window() else {
        return false;
    };
    let ua = window.navigator().user_agent().unwrap_or_default();
    let is_mac = ua.contains("Macintosh");
    let is_webkit_safari = ua.contains("AppleWebKit") && !ua.contains("Chrome");
    let is_remote = window
        .location()
        .hostname()
        .ok()
        .is_some_and(|h| h != "127.0.0.1" && h != "localhost" && h != "::1");
    !(is_mac && is_webkit_safari && is_remote)
}

#[cfg(target_arch = "wasm32")]
static WEB_CONSENT_GRANTS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashSet<String>>,
> = std::sync::OnceLock::new();

#[cfg(target_arch = "wasm32")]
pub(crate) fn has_local_live_voice_consent(origin: &str, engine: VoiceConversationEngine) -> bool {
    let key = consent_storage_key(origin, engine);
    if WEB_CONSENT_GRANTS
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
        .lock()
        .map(|g| g.contains(&key))
        .unwrap_or(false)
    {
        return true;
    }
    if !can_persist_consent_in_browser() {
        return false;
    }
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|storage| storage.get_item(&key).ok().flatten())
        .is_some_and(|v| v == "accepted")
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn remember_local_live_voice_consent(origin: &str, engine: VoiceConversationEngine) {
    let key = consent_storage_key(origin, engine);
    if let Ok(mut g) = WEB_CONSENT_GRANTS
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
        .lock()
    {
        g.insert(key.clone());
    }
    if can_persist_consent_in_browser()
        && let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten())
    {
        let _ = storage.set_item(&key, "accepted");
    }
}

/// Outside a desktop profile, Legacy `live-voice-consent.ts` keeps consent grants in memory
/// for the current window/process only — never persisting a shared file on disk.
#[cfg(not(target_arch = "wasm32"))]
static MEMORY_CONSENT_GRANTS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashSet<(String, VoiceConversationEngine)>>,
> = std::sync::OnceLock::new();

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn has_local_live_voice_consent(origin: &str, engine: VoiceConversationEngine) -> bool {
    MEMORY_CONSENT_GRANTS
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
        .lock()
        .map(|set| set.contains(&(origin.to_owned(), engine)))
        .unwrap_or(false)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn remember_local_live_voice_consent(origin: &str, engine: VoiceConversationEngine) {
    if let Ok(mut set) = MEMORY_CONSENT_GRANTS
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
        .lock()
    {
        set.insert((origin.to_owned(), engine));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn local_engine_store_path() -> Option<std::path::PathBuf> {
    Some(super::super::device::user_data_base()?.join("voice-conversation-engines.json"))
}

#[cfg(not(target_arch = "wasm32"))]
static LOCAL_ENGINE_CACHE: std::sync::OnceLock<
    std::sync::Mutex<Option<std::collections::HashMap<String, VoiceConversationEngine>>>,
> = std::sync::OnceLock::new();

#[cfg(not(target_arch = "wasm32"))]
static LOCAL_ENGINE_LOADING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(not(target_arch = "wasm32"))]
fn read_all_local_engines_from_file(
    path: &std::path::Path,
) -> std::collections::HashMap<String, VoiceConversationEngine> {
    let Ok(bytes) = std::fs::read(path) else {
        return std::collections::HashMap::new();
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return std::collections::HashMap::new();
    };
    let Some(obj) = value.as_object() else {
        return std::collections::HashMap::new();
    };
    obj.iter()
        .filter_map(|(k, v)| {
            let engine = VoiceConversationEngine::parse(v.as_str())?;
            Some((k.clone(), engine))
        })
        .collect()
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(super) fn read_local_engine_from_file(
    path: &std::path::Path,
    origin: &str,
) -> VoiceConversationEngine {
    read_all_local_engines_from_file(path)
        .get(origin)
        .copied()
        .unwrap_or(VoiceConversationEngine::Classic)
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn write_local_engine_to_file(
    path: &std::path::Path,
    origin: &str,
    engine: VoiceConversationEngine,
) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return false;
    }
    let mut map = match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<serde_json::Value>(&bytes) {
            Ok(serde_json::Value::Object(map)) => map,
            _ => return false,
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => serde_json::Map::new(),
        Err(_) => return false,
    };
    map.insert(
        origin.to_owned(),
        serde_json::Value::String(engine.as_str().to_owned()),
    );
    let Ok(payload) = serde_json::to_vec(&serde_json::Value::Object(map)) else {
        return false;
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let tmp = parent.join(format!(
        "voice-conversation-engines.{}.{stamp:x}.tmp",
        std::process::id()
    ));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let written = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut file = opts.open(&tmp)?;
        file.write_all(&payload)?;
        file.flush()?;
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    true
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_local_conversation_engine(origin: &str) -> VoiceConversationEngine {
    let cache = LOCAL_ENGINE_CACHE.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some(map) = guard.as_ref()
    {
        return map
            .get(origin)
            .copied()
            .unwrap_or(VoiceConversationEngine::Classic);
    }
    // Warm the cache off the UI thread so rendering/polling never blocks on disk I/O.
    if !LOCAL_ENGINE_LOADING.swap(true, std::sync::atomic::Ordering::AcqRel) {
        let _ = std::thread::Builder::new()
            .name("rune-conv-engine-read".into())
            .spawn(move || {
                let loaded = local_engine_store_path()
                    .map(|path| read_all_local_engines_from_file(&path))
                    .unwrap_or_default();
                if let Ok(mut guard) = LOCAL_ENGINE_CACHE
                    .get_or_init(|| std::sync::Mutex::new(None))
                    .lock()
                {
                    match guard.as_mut() {
                        Some(existing) => {
                            for (k, v) in loaded {
                                existing.entry(k).or_insert(v);
                            }
                        }
                        None => *guard = Some(loaded),
                    }
                }
                ENGINE_CHANGE_EPOCH.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                LOCAL_ENGINE_LOADING.store(false, std::sync::atomic::Ordering::Release);
            });
    }
    VoiceConversationEngine::Classic
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn write_local_conversation_engine(
    origin: &str,
    engine: VoiceConversationEngine,
) -> bool {
    let Some(path) = local_engine_store_path() else {
        return false;
    };
    if !write_local_engine_to_file(&path, origin, engine) {
        return false;
    }
    if let Ok(mut guard) = LOCAL_ENGINE_CACHE
        .get_or_init(|| std::sync::Mutex::new(None))
        .lock()
    {
        guard
            .get_or_insert_with(std::collections::HashMap::new)
            .insert(origin.to_owned(), engine);
    }
    true
}
