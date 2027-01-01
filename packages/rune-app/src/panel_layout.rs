//! Persistent side-panel width storage (FI4), independent of session-restore toggling.
//!
//! Reads/writes `panel-layout.json` inside the active Rune profile directory on desktop and
//! `localStorage` under Solid's layout keys on Web. The first desktop workspace import
//! supplies the selected profile's Solid widths through the Rune snapshot.
pub(crate) const MAX_PANEL_WIDTH: u16 = 16_384;
pub(crate) const PANEL_WIDTH_KEYS: [&str; 2] = [
    "opencode-session-sidebar-width-v8",
    "opencode-session-right-drawer-width-v1",
];
use rune_theme_codenomad::shell::PANEL_MIN;
use serde_json::Value;
#[cfg(not(target_arch = "wasm32"))]
use serde_json::{Map, json};
#[cfg(not(target_arch = "wasm32"))]
use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};

#[cfg(not(target_arch = "wasm32"))]
const PANEL_LAYOUT_FILE: &str = "panel-layout.json";
#[cfg(not(target_arch = "wasm32"))]
static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);
#[cfg(not(target_arch = "wasm32"))]
static PENDING_SAVES: LazyLock<Mutex<HashMap<PathBuf, u64>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
#[cfg(not(target_arch = "wasm32"))]
static PUBLISH_LOCK: Mutex<()> = Mutex::new(());
#[cfg(not(target_arch = "wasm32"))]
const MAX_LAYOUT_BYTES: usize = 8 * 1024;
#[cfg(not(target_arch = "wasm32"))]
const MAX_SOLID_CLIENT_STATE_BYTES: usize = 2 * 1024 * 1024;

fn parse_width_value(value: Option<&Value>, side: usize) -> Option<u16> {
    let raw = value?;
    let parsed = match raw {
        Value::String(text) => text.trim().parse::<f64>().ok()?,
        Value::Number(num) => num.as_f64()?,
        _ => return None,
    };
    if !parsed.is_finite() {
        return None;
    }
    let min = f64::from(PANEL_MIN[side]);
    let max = f64::from(MAX_PANEL_WIDTH);
    if !(min..=max).contains(&parsed) {
        return None;
    }
    Some(parsed.round() as u16)
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn widths_from_layout_map(layout: &Map<String, Value>) -> [Option<u16>; 2] {
    [
        parse_width_value(layout.get(PANEL_WIDTH_KEYS[0]), 0),
        parse_width_value(layout.get(PANEL_WIDTH_KEYS[1]), 1),
    ]
}

/// Extract a single layout entry from a layout-only JSON file (`layout.*`), a Solid single-window
/// envelope (`snapshot.layout.*`), or a Solid v3 multi-window `client-state.json`
/// (`windows[activeWindowId].snapshot.layout.*`).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn extract_layout_value(bytes: &[u8], key: &str) -> Option<Value> {
    let mut value = None;
    visit_layouts(bytes, |layout| {
        value = layout.get(key).cloned();
        value.is_some()
    });
    value
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn visit_layouts(bytes: &[u8], mut visit: impl FnMut(&Map<String, Value>) -> bool) {
    let Ok(root) = serde_json::from_slice::<Value>(bytes) else {
        return;
    };
    fn layout(value: &Value) -> Option<&Map<String, Value>> {
        value.get("layout")?.as_object()
    }
    for candidate in [Some(&root), root.get("snapshot")].into_iter().flatten() {
        if layout(candidate).is_some_and(&mut visit) {
            return;
        }
    }
    let Some(windows) = root.get("windows").and_then(Value::as_object) else {
        return;
    };
    let active = root.get("activeWindowId").and_then(Value::as_str);
    for window in active.and_then(|id| windows.get(id)).into_iter().chain(
        windows
            .iter()
            .filter(|(id, _)| Some(id.as_str()) != active)
            .map(|(_, win)| win),
    ) {
        if layout(window.get("snapshot").unwrap_or(window)).is_some_and(&mut visit) {
            return;
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_panel_widths(bytes: &[u8]) -> Option<[Option<u16>; 2]> {
    let root: Value = serde_json::from_slice(bytes).ok()?;
    root["layout"].as_object().map(widths_from_layout_map)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn encode_panel_widths(widths: [Option<u16>; 2]) -> Vec<u8> {
    let mut layout = Map::new();
    for (side, key) in PANEL_WIDTH_KEYS.iter().enumerate() {
        if let Some(width) = widths[side]
            && f32::from(width) >= PANEL_MIN[side]
            && width <= MAX_PANEL_WIDTH
        {
            layout.insert((*key).to_owned(), json!(width.to_string()));
        }
    }
    serde_json::to_vec(&json!({ "version": 1, "layout": layout })).unwrap_or_default()
}

pub(crate) fn merge_widths(
    primary: [Option<u16>; 2],
    fallback: [Option<u16>; 2],
) -> [Option<u16>; 2] {
    [primary[0].or(fallback[0]), primary[1].or(fallback[1])]
}

#[cfg(not(target_arch = "wasm32"))]
fn read_bounded(path: &Path, limit: usize) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::with_capacity((meta.len() as usize).min(limit));
    file.take(limit as u64 + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= limit).then_some(bytes)
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
fn solid_scopes_root() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA").map(|dir| PathBuf::from(dir).join("CodeNomad").join("scopes"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|dir| {
            PathBuf::from(dir)
                .join("Library")
                .join("Application Support")
                .join("CodeNomad")
                .join("scopes")
        })
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|dir| dir.join("CodeNomad").join("scopes"))
    }
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
fn default_solid_client_state_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    if let Some(home) = home {
        let root = PathBuf::from(home).join(".codenomad").join("client-state");
        paths.push(root.join("v3").join("client-state.json"));
        paths.push(root.join("v2").join("client-state.json"));
        paths.push(root.join("client-state.json"));
    }
    paths
}

#[cfg(not(target_arch = "wasm32"))]
fn read_layout_value_from_file(path: &Path, key: &str) -> Option<(SystemTime, Value)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_SOLID_CLIENT_STATE_BYTES as u64 {
        return None;
    }
    let bytes = read_bounded(path, MAX_SOLID_CLIENT_STATE_BYTES)?;
    let value = extract_layout_value(&bytes, key)?;
    Some((meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), value))
}

#[cfg(not(target_arch = "wasm32"))]
fn read_solid_layout_value_in_filtered(
    scopes_root: &Path,
    key: &str,
    prefix: Option<&str>,
) -> Option<(SystemTime, Value)> {
    let entries = fs::read_dir(scopes_root).ok()?;
    let mut candidates: Vec<(SystemTime, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with("trial-") || name_str.starts_with("compare-") {
            continue;
        }
        if let Some(prefix) = prefix
            && !name_str.starts_with(prefix)
        {
            continue;
        }
        let path = entry.path().join("client-state").join("client-state.json");
        if let Ok(meta) = fs::symlink_metadata(&path)
            && meta.is_file()
            && meta.len() <= MAX_SOLID_CLIENT_STATE_BYTES as u64
        {
            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            candidates.push((mtime, path));
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    for (mtime, path) in candidates.into_iter().take(16) {
        if let Some(bytes) = read_bounded(&path, MAX_SOLID_CLIENT_STATE_BYTES)
            && let Some(value) = extract_layout_value(&bytes, key)
        {
            return Some((mtime, value));
        }
    }
    None
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_solid_layout_value_from(
    profile: Option<&str>,
    scopes_root: Option<&Path>,
    default_paths: &[PathBuf],
    key: &str,
) -> Option<(SystemTime, Value)> {
    let trimmed = profile.map(str::trim).filter(|raw| !raw.is_empty());
    if trimmed.is_some_and(|p| {
        p.as_bytes()
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"trial-"))
            || p.as_bytes()
                .get(..8)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"compare-"))
    }) {
        return None;
    }

    let newest_default = || {
        let mut best: Option<(SystemTime, Value)> = None;
        let mut consider = |candidate: (SystemTime, Value)| {
            if best.as_ref().is_none_or(|(prev, _)| candidate.0 > *prev) {
                best = Some(candidate);
            }
        };
        if let Some(electron_root) = scopes_root.and_then(Path::parent)
            && let Some(found) =
                read_layout_value_from_file(&electron_root.join("client-state.json"), key)
        {
            consider(found);
        }
        for path in default_paths {
            if let Some(found) = read_layout_value_from_file(path, key) {
                consider(found);
            }
        }
        best
    };

    match trimmed {
        Some(p) if p.eq_ignore_ascii_case("default") || p.eq_ignore_ascii_case("stable") => {
            if let Some(found) = newest_default() {
                return Some(found);
            }
            scopes_root.and_then(|root| read_solid_layout_value_in_filtered(root, key, None))
        }
        Some(named) => {
            let mut prefix = named.to_ascii_lowercase();
            prefix.push('-');
            if let Some(found) = scopes_root
                .and_then(|root| read_solid_layout_value_in_filtered(root, key, Some(&prefix)))
            {
                return Some(found);
            }
            let mut best = newest_default();
            if let Some(found) =
                scopes_root.and_then(|root| read_solid_layout_value_in_filtered(root, key, None))
                && best.as_ref().is_none_or(|(prev, _)| found.0 > *prev)
            {
                best = Some(found);
            }
            best
        }
        None => {
            let mut best = newest_default();
            if let Some(found) =
                scopes_root.and_then(|root| read_solid_layout_value_in_filtered(root, key, None))
                && best.as_ref().is_none_or(|(prev, _)| found.0 > *prev)
            {
                best = Some(found);
            }
            best
        }
    }
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
pub(crate) fn read_solid_layout_value(key: &str) -> Option<(SystemTime, Value)> {
    if !allow_solid_seed() {
        return None;
    }
    let profile = crate::platform::data_profiles::active().ok()?;
    if let Some(path) = profile.scoped_client_state()
        && let Some(value) = read_layout_value_from_file(&path, key)
    {
        return Some(value);
    }
    let scopes_root = solid_scopes_root();
    let default_paths = default_solid_client_state_paths();
    read_solid_layout_value_from(
        Some(&profile.key),
        scopes_root.as_deref(),
        &default_paths,
        key,
    )
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
fn allow_solid_seed() -> bool {
    crate::platform::data_profiles::active()
        .is_ok_and(|p| !p.key.starts_with("trial-") && !p.key.starts_with("compare-"))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn load_native(directory: &Path) -> [Option<u16>; 2] {
    load_native_with_fallback(directory, [None; 2])
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn load_native_with_fallback(
    directory: &Path,
    snapshot_fallback: [Option<u16>; 2],
) -> [Option<u16>; 2] {
    let own = read_bounded(&directory.join(PANEL_LAYOUT_FILE), MAX_LAYOUT_BYTES)
        .and_then(|bytes| parse_panel_widths(&bytes))
        .unwrap_or([None; 2]);
    merge_widths(own, snapshot_fallback)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn claim_save_ticket(directory: &Path) -> u64 {
    let mut pending = PENDING_SAVES.lock().unwrap_or_else(|e| e.into_inner());
    let ticket = SAVE_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    pending.insert(directory.to_owned(), ticket);
    ticket
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn save_native(directory: &Path, widths: [Option<u16>; 2]) {
    let ticket = claim_save_ticket(directory);
    save_native_with_ticket(directory, widths, ticket);
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn save_native_with_ticket(directory: &Path, widths: [Option<u16>; 2], ticket: u64) {
    let bytes = encode_panel_widths(widths);
    let tmp = directory.join(format!(
        "{PANEL_LAYOUT_FILE}.{}.{ticket}.tmp",
        std::process::id()
    ));
    let dst = directory.join(PANEL_LAYOUT_FILE);
    let staged = !bytes.is_empty()
        && bytes.len() <= MAX_LAYOUT_BYTES
        && fs::create_dir_all(directory).is_ok()
        && fs::write(&tmp, &bytes).is_ok();
    let published = {
        // Keep the ticket check and rename ordered without blocking claims on disk I/O.
        let _publish = PUBLISH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut pending = PENDING_SAVES.lock().unwrap_or_else(|e| e.into_inner());
        if pending.get(directory) == Some(&ticket) {
            pending.remove(directory);
            drop(pending);
            staged && fs::rename(&tmp, &dst).is_ok()
        } else {
            false
        }
    };
    if !published {
        let _ = fs::remove_file(&tmp);
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn load_browser() -> [Option<u16>; 2] {
    let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) else {
        return [None; 2];
    };
    let mut out = [None; 2];
    for (side, key) in PANEL_WIDTH_KEYS.iter().enumerate() {
        if let Ok(Some(raw)) = storage.get_item(key) {
            out[side] = parse_width_value(Some(&Value::String(raw)), side);
        }
    }
    out
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn save_browser(side: usize, width: u16) {
    if side >= PANEL_WIDTH_KEYS.len()
        || f32::from(width) < PANEL_MIN[side]
        || width > MAX_PANEL_WIDTH
    {
        return;
    }
    if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = storage.set_item(PANEL_WIDTH_KEYS[side], &width.to_string());
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn parses_saved_panel_widths_with_bounds() {
        let encoded = encode_panel_widths([Some(360), Some(582)]);
        assert_eq!(parse_panel_widths(&encoded), Some([Some(360), Some(582)]));

        let out_of_bounds = br#"{"layout":{"opencode-session-sidebar-width-v8":"50","opencode-session-right-drawer-width-v1":"99999"}}"#;
        assert_eq!(parse_panel_widths(out_of_bounds), Some([None, None]));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn native_panel_layout_round_trips() {
        let root = std::env::temp_dir().join(format!(
            "codenomad-fi4-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let rune_dir = root.join("rune");
        save_native(&rune_dir, [Some(320), Some(582)]);
        let loaded = load_native(&rune_dir);
        assert_eq!(loaded, [Some(320), Some(582)]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn save_tickets_supersede_older_writes_only_in_the_same_directory() {
        let root = std::env::temp_dir().join(codenomad_client::http::client_id().unwrap());
        let first = root.join("first");
        let second = root.join("second");
        let stale_ticket = claim_save_ticket(&first);
        let first_ticket = claim_save_ticket(&first);
        let second_ticket = claim_save_ticket(&second);

        save_native_with_ticket(&first, [Some(320), None], first_ticket);
        save_native_with_ticket(&second, [Some(340), None], second_ticket);
        save_native_with_ticket(&first, [Some(360), None], stale_ticket);

        assert_eq!(load_native(&first), [Some(320), None]);
        assert_eq!(load_native(&second), [Some(340), None]);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn reads_solid_right_panel_customization_matching_active_profile() {
        let root = std::env::temp_dir().join(format!(
            "codenomad-st5-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let scopes_dir = root.join("scopes");
        let dev_scope = scopes_dir.join("dev-abc123").join("client-state");
        let trial_scope = scopes_dir.join("trial-xyz").join("client-state");
        let default_v3 = root.join("default-v3");
        fs::create_dir_all(&dev_scope).unwrap();
        fs::create_dir_all(&trial_scope).unwrap();
        fs::create_dir_all(&default_v3).unwrap();

        let key = "opencode-session-right-panel-customization-v1";
        let dev_payload = br#"{"version":3,"activeWindowId":"w1","windows":{"w1":{"snapshot":{"layout":{"opencode-session-right-panel-customization-v1":"{\"statusSectionOrder\":[\"permissions\",\"provider-usage\",\"tokens\",\"plugins\",\"background-processes\"],\"hiddenStatusSectionIds\":[\"mcp\"]}"}}}}}"#;
        let default_payload = br#"{"version":3,"activeWindowId":"w1","windows":{"w1":{"snapshot":{"layout":{"opencode-session-right-panel-customization-v1":"{\"statusSectionOrder\":[\"tokens\",\"permissions\"],\"hiddenStatusSectionIds\":[]}"}}}}}"#;
        let trial_payload = br#"{"version":3,"activeWindowId":"w1","windows":{"w1":{"snapshot":{"layout":{"opencode-session-right-panel-customization-v1":"{\"statusSectionOrder\":[\"mcp\"],\"hiddenStatusSectionIds\":[\"tokens\"]}"}}}}}"#;

        fs::write(dev_scope.join("client-state.json"), dev_payload).unwrap();
        fs::write(default_v3.join("client-state.json"), default_payload).unwrap();
        fs::write(trial_scope.join("client-state.json"), trial_payload).unwrap();

        let defaults = [default_v3.join("client-state.json")];
        let (_, dev_val) =
            read_solid_layout_value_from(Some("dev"), Some(&scopes_dir), &defaults, key)
                .expect("dev profile must resolve matching dev scope");
        assert!(
            dev_val
                .as_str()
                .unwrap()
                .contains("\"hiddenStatusSectionIds\":[\"mcp\"]")
        );

        let (_, default_val) =
            read_solid_layout_value_from(Some("stable"), Some(&scopes_dir), &defaults, key)
                .expect("stable profile must prefer default client-state");
        assert!(
            default_val
                .as_str()
                .unwrap()
                .contains("\"statusSectionOrder\":[\"tokens\",\"permissions\"]")
        );

        let single_window = br#"{"version":2,"restoreEnabled":true,"snapshot":{"version":2,"layout":{"opencode-session-right-panel-customization-v1":"{\"statusSectionOrder\":[\"permissions\",\"tokens\"],\"hiddenStatusSectionIds\":[\"mcp\"]}"}}}"#;
        let extracted = extract_layout_value(single_window, key)
            .expect("Solid single-window snapshot.layout must parse");
        assert!(
            extracted
                .as_str()
                .unwrap()
                .contains("\"hiddenStatusSectionIds\":[\"mcp\"]")
        );

        assert!(
            read_solid_layout_value_from(Some("trial-bench"), Some(&scopes_dir), &defaults, key)
                .is_none(),
            "trial profiles must not read Solid client-state"
        );

        let _ = fs::remove_dir_all(&root);
    }
}
