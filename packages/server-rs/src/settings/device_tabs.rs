//! Each browser document updates one slot in the pairing's atomic UI-state merge.
use super::{Doc, Value, json};

pub(super) fn admit_window(snapshot: &mut Value) -> bool {
    let Some(windows) = snapshot.get_mut("windows") else { return true };
    let Some(windows) = windows.as_object_mut().filter(|w| w.len() == 1) else { return false };
    let Some((id, window)) = windows.iter_mut().next() else { return false };
    if !id.strip_prefix("rune-").is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        || !window["open"].is_array()
        || window.get("closed").is_some_and(|v| v != true)
    {
        return false;
    }
    window["time"] = json!(chrono::Utc::now().timestamp_millis());
    true
}

pub(super) fn compact_windows(snapshot: &mut Value) {
    let Some(windows) = snapshot.get_mut("windows").and_then(Value::as_object_mut) else { return };
    // Keep a bounded set of departure markers: a PATCH still in flight at
    // pagehide merges into the marker and cannot reopen the departed page.
    for closed in [true, false] {
        let mut keys: Vec<_> = windows
            .iter()
            .filter(|(_, row)| (row["closed"] == true) == closed)
            .map(|(key, row)| (row["time"].as_i64().unwrap_or_default(), key.clone()))
            .collect();
        keys.sort_unstable_by(|a, b| b.cmp(a));
        for (_, key) in keys.into_iter().skip(crate::events::DEVICE_STREAMS) {
            windows.remove(&key);
        }
    }
}

pub(super) fn combine_windows(snapshot: &mut Doc) {
    let Some(Value::Object(windows)) = snapshot.remove("windows") else { return };
    let mut entries = Doc::new();
    for window in windows.values().filter(|w| w["closed"] != true) {
        for row in window["open"].as_array().into_iter().flatten() {
            if let Some(key) = row["key"].as_str() {
                entries.insert(key.to_owned(), row.clone());
            }
        }
    }
    snapshot.insert("open".into(), Value::Array(entries.into_values().collect()));
}

#[test]
fn blank_sibling_and_late_departure_do_not_clear_another_page() {
    let a = "rune-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let b = "rune-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let mut snapshot = json!({});
    let mut update = |id: &str, page: Value| {
        let mut patch = json!({"windows":{(id):page}});
        assert!(admit_window(&mut patch));
        snapshot = super::document::merge(&snapshot, &patch);
        compact_windows(&mut snapshot);
        let mut view = snapshot.as_object().unwrap().clone();
        combine_windows(&mut view);
        view.remove("open").unwrap()
    };
    let one = json!({"key":"1"});
    let two = json!({"key":"2"});
    update(a, json!({"open":[one]}));
    assert_eq!(update(b, json!({"open":[]})), json!([one]));
    assert_eq!(update(b, json!({"open":[one,two]})), json!([one, two]));
    assert_eq!(update(b, json!({"closed":true,"open":[]})), json!([one]));
    assert_eq!(update(b, json!({"open":[two]})), json!([one]));
    assert_eq!(update(a, json!({"open":[]})), json!([]));
}
