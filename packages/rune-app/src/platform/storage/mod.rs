use crate::history::Result;
use codenomad_client::timeline::SAVED_BYTES as OUTLINE_BYTES;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

pub(crate) const MAX_BYTES: usize = 1024 * 1024;
pub(crate) const FILE_WRAP_KEY: &str = "opencode-session-right-panel-files-word-wrap-v1";
pub(crate) const MAX_DRAFT_BLOB_FILE: usize = 20 * 1024 * 1024;

pub(crate) fn valid_draft_blob_digest(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Attachment bytes by SHA-256, stored beside the snapshot that names them.
pub(crate) type Payloads = BTreeMap<String, Arc<[u8]>>;

pub(crate) trait DraftSnapshot: Sized + Send + 'static {
    fn decode_saved(bytes: &[u8]) -> Result<Self>;
    fn draft_blob_payloads(&self) -> Payloads;
    fn draft_blob_digests(&self) -> BTreeSet<String>;
    fn admitted_draft_blobs(&self, read: impl FnMut(&str, usize) -> Option<Arc<[u8]>>) -> Payloads;
    fn attach_draft_blob_bytes(&mut self, payloads: &Payloads);
}

pub(crate) fn draft_payloads<S: DraftSnapshot>(snapshot: &S) -> Payloads {
    snapshot.draft_blob_payloads()
}

/// The payloads a snapshot may store, within its limits.
fn admitted_payloads<S: DraftSnapshot>(snapshot: &S, payloads: &Payloads) -> Payloads {
    snapshot.admitted_draft_blobs(|digest, limit| {
        payloads
            .get(digest)
            .filter(|bytes| bytes.len() <= limit)
            .cloned()
    })
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn browser_file_wrap() -> Option<bool> {
    let storage = web_sys::window()?.local_storage().ok()??;
    match storage.get_item(FILE_WRAP_KEY).ok()??.as_str() {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn set_browser_file_wrap(wrap: bool) {
    if let Some(storage) =
        web_sys::window().and_then(|window| window.local_storage().ok().flatten())
    {
        let _ = storage.set_item(FILE_WRAP_KEY, if wrap { "on" } else { "off" });
    }
}

const FILE_DRAFT_BYTES: usize = 256 * 1024;
pub(crate) const PREVIEW_HISTORY_BYTES: usize = 256 * 1024;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const PREVIEW_HISTORY_FILE: &str = "preview-history.json";
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const TRANSCRIPTS_CACHE_FILE: &str = "recent-transcripts-v1.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RestoreMode {
    Enabled,
    Disabled,
    Unknown,
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) trait WebDepartStorage {
    fn set_item(&mut self, key: &str, value: &str) -> std::result::Result<(), ()>;
    fn remove_item(&mut self, key: &str) -> std::result::Result<(), ()>;
}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Copy)]
pub(crate) struct WebRestoreKeys<'a> {
    pub state: &'a str,
    pub released: &'a str,
    pub file_drafts: &'a str,
    pub outlines: &'a str,
    pub preview_history: &'a str,
    pub restore_disabled: &'a str,
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) struct WebRestoreState<'a> {
    pub restore: &'a mut RestoreMode,
    pub snapshot_suppressed: &'a mut bool,
    pub staged_snapshot: &'a mut Vec<u8>,
    pub pending_file_drafts: &'a mut Option<Vec<u8>>,
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn remove_web_startup_keys(
    storage: &mut impl WebDepartStorage,
    keys: WebRestoreKeys<'_>,
) -> ClearOutcome {
    let key_ok = storage.remove_item(keys.state).is_ok();
    let released_ok = storage.remove_item(keys.released).is_ok();
    let drafts_ok = storage.remove_item(keys.file_drafts).is_ok();
    let outlines_ok = storage.remove_item(keys.outlines).is_ok();
    let preview_history_ok = storage.remove_item(keys.preview_history).is_ok();
    ClearOutcome {
        state_ok: key_ok && released_ok,
        outlines_ok,
        drafts_ok,
        preview_history_ok,
        #[cfg(not(target_arch = "wasm32"))]
        transcripts_ok: true,
    }
}

/// Applies `set_restore_enabled` to Web storage state.
///
/// Keeps `pending_file_drafts` (open editors staged by `begin_startup_mutation`) only after a
/// successful `Disabled -> Enabled` transition that purged leftover keys; on failure, disable,
/// or enable from `Unknown`/`Enabled`, clears the open-only subset so `pagehide` cannot overwrite
/// `FILE_DRAFTS` and lose unopened drafts.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn set_web_restore_enabled(
    storage: &mut impl WebDepartStorage,
    keys: WebRestoreKeys<'_>,
    enabled: bool,
    state: WebRestoreState<'_>,
) -> Result<bool> {
    let prev = *state.restore;
    let staged_drafts = state.pending_file_drafts.take();
    if enabled {
        // Only purge leftover startup keys when transitioning from a confirmed Disabled state;
        // an unreadable/malformed preference must not erase user data on enable.
        if prev == RestoreMode::Disabled && !remove_web_startup_keys(storage, keys).all_ok() {
            return Err("startup state cleanup failed".into());
        }
        if storage.remove_item(keys.restore_disabled).is_err() {
            return Err("state write failed".into());
        }
        *state.restore = RestoreMode::Enabled;
        *state.snapshot_suppressed = false;
        if prev == RestoreMode::Disabled {
            *state.pending_file_drafts = staged_drafts;
        }
        Ok(true)
    } else {
        if storage.set_item(keys.restore_disabled, "true").is_err() {
            return Err("state write failed".into());
        }
        *state.restore = RestoreMode::Disabled;
        *state.snapshot_suppressed = false;
        state.staged_snapshot.clear();
        Ok(remove_web_startup_keys(storage, keys).all_ok())
    }
}

/// Validates and writes a Web startup snapshot, clearing any stale `released` marker.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn write_web_snapshot(
    storage: &mut impl WebDepartStorage,
    state_key: &str,
    released_key: &str,
    bytes: &[u8],
) -> Result<()> {
    if bytes.len() > MAX_BYTES {
        return Err("state too large".into());
    }
    let value = std::str::from_utf8(bytes)?;
    storage
        .set_item(state_key, value)
        .map_err(|_| "state write failed")?;
    storage
        .remove_item(released_key)
        .map_err(|_| "state write failed".into())
}

/// Persists the final Web snapshot on exit and clears post-Clear suppression so `pagehide`
/// requires the `released` marker before releasing server workspace records.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn save_web_exit_state(
    storage: &mut impl WebDepartStorage,
    state_key: &str,
    released_key: &str,
    bytes: Vec<u8>,
    staged_snapshot: &mut Vec<u8>,
    snapshot_suppressed: &mut bool,
) -> Result<()> {
    if bytes.is_empty() {
        return Err("snapshot not saved".into());
    }
    write_web_snapshot(storage, state_key, released_key, &bytes)?;
    *staged_snapshot = bytes;
    *snapshot_suppressed = false;
    Ok(())
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) struct WebDepartKeys<'a> {
    pub state: &'a str,
    pub file_drafts: &'a str,
    pub released: &'a str,
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) struct WebDepartInput<'a> {
    pub frozen: bool,
    pub retain_records: bool,
    pub restore: RestoreMode,
    pub snapshot_suppressed: bool,
    pub snapshot: Option<&'a [u8]>,
    pub pending_file_drafts: Option<Option<&'a [u8]>>,
    pub max_file_draft_bytes: usize,
    pub keys: WebDepartKeys<'a>,
}

/// Persists staged Web startup state on `pagehide` and returns whether server workspace records
/// may safely be released. Any failure persisting pending file drafts (including `sessionStorage`
/// quota errors after Clear) keeps records intact.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn depart_web_state(
    storage: &mut impl WebDepartStorage,
    input: WebDepartInput<'_>,
) -> bool {
    if input.frozen || input.restore == RestoreMode::Unknown {
        // An unconfirmed startup-state mutation or unreadable preference must keep records.
        return false;
    }
    if input.restore == RestoreMode::Disabled {
        return !input.retain_records;
    }
    let drafts_ok = match input.pending_file_drafts {
        Some(None) => true,
        None => false,
        Some(Some(bytes)) => {
            bytes.len() <= input.max_file_draft_bytes
                && std::str::from_utf8(bytes)
                    .is_ok_and(|text| storage.set_item(input.keys.file_drafts, text).is_ok())
        }
    };
    if input.snapshot_suppressed {
        return drafts_ok && !input.retain_records;
    }
    let snapshot_ok = input.snapshot.is_some_and(|bytes| {
        !bytes.is_empty()
            && std::str::from_utf8(bytes)
                .is_ok_and(|text| storage.set_item(input.keys.state, text).is_ok())
    });
    drafts_ok
        && snapshot_ok
        && !input.retain_records
        && storage.set_item(input.keys.released, "1").is_ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClearOutcome {
    pub state_ok: bool,
    pub outlines_ok: bool,
    pub drafts_ok: bool,
    pub preview_history_ok: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub transcripts_ok: bool,
}

impl ClearOutcome {
    pub fn all_ok(self) -> bool {
        let cleared =
            self.state_ok && self.outlines_ok && self.drafts_ok && self.preview_history_ok;
        #[cfg(not(target_arch = "wasm32"))]
        let cleared = cleared && self.transcripts_ok;
        cleared
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn configured_directory() -> Option<std::path::PathBuf> {
    crate::platform::setting("CODENOMAD_PROFILE")
        .filter(|profile| profile.starts_with("trial-"))?;
    crate::platform::setting("RUNE_STATE_DIR").map(std::path::PathBuf::from)
}

#[cfg(not(target_arch = "wasm32"))]
fn suppress_unbacked_warning_for(
    android: bool,
    headless: bool,
    args: &[String],
    profile: Option<&str>,
) -> bool {
    android
        || headless
        || profile.is_some_and(|profile| profile.starts_with("trial-"))
        || args
            .iter()
            .any(|arg| crate::platform::launch::is_qualification_arg(arg))
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn suppress_unbacked_warning() -> bool {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Ignore inherited CI `trial-*` profiles during `cargo test` so unit tests can exercise the
    // unbacked warning deterministically regardless of runner environment variables.
    let profile = (!cfg!(test))
        .then(|| crate::platform::setting("CODENOMAD_PROFILE"))
        .flatten();
    suppress_unbacked_warning_for(
        cfg!(mobile),
        rune_theme_codenomad::shell::is_headless(),
        &args,
        profile.as_deref(),
    )
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn standalone_directory(backend_base: &str) -> Option<std::path::PathBuf> {
    if cfg!(any(test, feature = "test-support")) {
        return None;
    }
    #[cfg(mobile)]
    {
        let _ = backend_base;
        crate::platform::paired_device::mobile_app_data_dir().map(|dir| dir.join("state"))
    }
    #[cfg(not(mobile))]
    {
        if suppress_unbacked_warning() {
            return None;
        }
        crate::host::standalone_state_directory(backend_base)
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
pub use native::Store;
#[cfg(mobile)]
pub(crate) use native::android_startup_generation;
#[cfg(all(not(target_arch = "wasm32"), test))]
pub(crate) use native::reset_android_unconfirmed_dir_for_test;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(crate) use native::windows;
#[cfg(all(not(target_arch = "wasm32"), any(mobile, test)))]
pub(crate) use native::{
    acknowledge_startup_unconfirmed_warning, begin_android_startup_check,
    clear_unconfirmed_preference_writes, peek_unconfirmed_preference_writes_async,
    persist_unconfirmed_preference_writes,
};

#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{Store, cancel_openings};
#[cfg(any(target_arch = "wasm32", test))]
mod web_departure;
#[cfg(target_arch = "wasm32")]
pub(crate) use web::{live_pages, register_page, tab_publisher};

pub fn unix_millis() -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis().min(9_007_199_254_740_991) as u64)
    }
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now().clamp(0.0, 9_007_199_254_740_991.0) as u64
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod tests;
