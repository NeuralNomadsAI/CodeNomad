//! Global store and platform persistence for right-panel customization.

use super::model::RightPanelCustomization;
use std::sync::Mutex;

#[cfg(any(target_arch = "wasm32", not(test)))]
pub(crate) const STORAGE_KEY: &str = "opencode-session-right-panel-customization-v1";

#[cfg(not(test))]
static GLOBAL_CONFIG: Mutex<Option<RightPanelCustomization>> = Mutex::new(None);

#[cfg(test)]
static TEST_CONFIGS: Mutex<
    Option<std::collections::HashMap<std::thread::ThreadId, RightPanelCustomization>>,
> = Mutex::new(None);

fn with_global_config<R>(f: impl FnOnce(&mut RightPanelCustomization) -> R) -> R {
    #[cfg(not(test))]
    {
        let mut slot = GLOBAL_CONFIG
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let cfg = slot.get_or_insert_with(load_persisted);
        f(cfg)
    }
    #[cfg(test)]
    {
        let mut map = TEST_CONFIGS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = map
            .get_or_insert_with(std::collections::HashMap::new)
            .entry(std::thread::current().id())
            .or_insert_with(load_persisted);
        f(entry)
    }
}

pub(crate) fn current() -> RightPanelCustomization {
    with_global_config(|cfg| cfg.clone())
}

pub(crate) fn mutate(f: impl FnOnce(&mut RightPanelCustomization) -> bool) -> bool {
    let next = with_global_config(|cfg| f(cfg).then(|| cfg.clone()));
    if let Some(cfg) = next {
        save_persisted(&cfg);
        true
    } else {
        false
    }
}

pub(crate) fn reset() {
    let next = RightPanelCustomization::default();
    with_global_config(|cfg| {
        *cfg = next.clone();
    });
    save_persisted(&next);
}

#[cfg(test)]
pub(crate) fn set_for_test(config: RightPanelCustomization) {
    with_global_config(|cfg| {
        *cfg = config;
    });
}

#[cfg(target_arch = "wasm32")]
fn load_persisted() -> RightPanelCustomization {
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|storage| storage.get_item(STORAGE_KEY).ok().flatten())
        .map(|raw| RightPanelCustomization::parse(&raw))
        .unwrap_or_default()
}

#[cfg(target_arch = "wasm32")]
fn save_persisted(config: &RightPanelCustomization) {
    if let Some(raw) = config.to_json_string()
        && let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten())
    {
        let _ = storage.set_item(STORAGE_KEY, &raw);
    }
}

#[cfg(all(not(target_arch = "wasm32"), test))]
fn load_persisted() -> RightPanelCustomization {
    RightPanelCustomization::default()
}

#[cfg(all(not(target_arch = "wasm32"), test))]
fn save_persisted(_config: &RightPanelCustomization) {}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
fn persistence_path() -> Option<std::path::PathBuf> {
    if let Some(dir) = crate::platform::setting("RUNE_STATE_DIR").filter(|v| !v.is_empty()) {
        return Some(std::path::PathBuf::from(dir).join("right-panel-customization.json"));
    }
    crate::platform::setting("USERPROFILE")
        .or_else(|| crate::platform::setting("HOME"))
        .filter(|v| !v.is_empty())
        .map(|home| {
            std::path::PathBuf::from(home)
                .join(".config")
                .join("codenomad")
                .join("right-panel-customization.json")
        })
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn load_persisted_with(
    own_path: Option<&std::path::Path>,
    solid_seed: Option<(std::time::SystemTime, serde_json::Value)>,
) -> RightPanelCustomization {
    let own = own_path.and_then(|path| {
        let meta = std::fs::symlink_metadata(path).ok()?;
        if !meta.is_file() || meta.len() > 64 * 1024 {
            return None;
        }
        let raw = std::fs::read_to_string(path).ok()?;
        let parsed = serde_json::from_str::<serde_json::Value>(&raw).ok()?;
        if !parsed.is_object() {
            return None;
        }
        let mtime = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        Some((mtime, RightPanelCustomization::from_json(&parsed)))
    });
    let solid = solid_seed.and_then(|(mtime, value)| {
        RightPanelCustomization::from_layout_value(&value).map(|cfg| (mtime, cfg))
    });
    match (own, solid) {
        (Some((own_mtime, own_cfg)), Some((solid_mtime, solid_cfg))) => {
            if solid_mtime > own_mtime {
                solid_cfg
            } else {
                own_cfg
            }
        }
        (Some((_, own_cfg)), None) => own_cfg,
        (None, Some((_, solid_cfg))) => solid_cfg,
        (None, None) => RightPanelCustomization::default(),
    }
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
fn load_persisted() -> RightPanelCustomization {
    let own_path = persistence_path();
    let solid_seed = crate::workspace::panel_layout::read_solid_layout_value(STORAGE_KEY);
    load_persisted_with(own_path.as_deref(), solid_seed)
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
fn save_persisted(config: &RightPanelCustomization) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);
    static SAVE_LOCK: Mutex<()> = Mutex::new(());

    let Some(path) = persistence_path() else {
        return;
    };
    let Some(raw) = config.to_json_string() else {
        return;
    };
    let seq = SAVE_SEQ.fetch_add(1, Ordering::AcqRel) + 1;
    crate::platform::spawn(async move {
        let _ = tokio::task::spawn_blocking(move || {
            let _guard = SAVE_LOCK.lock().ok();
            if SAVE_SEQ.load(Ordering::Acquire) != seq {
                return;
            }
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let tmp = path.with_extension(format!("json.{seq}.tmp"));
            if std::fs::write(&tmp, raw.as_bytes()).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        })
        .await;
    });
}
