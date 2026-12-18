//! Each browser document updates one slot in the pairing's atomic UI-state merge.
use serde_json::{Value, json};

use super::document::Doc;

// Browser documents may outnumber simultaneous SSE connections. Reserve
// the same number of nonempty publishers as tabs in a CodeNomad window.
const MAX_WINDOWS: usize = 32;

fn page_id(id: &str) -> bool {
    id.strip_prefix("rune-").is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(super) fn admit_window(snapshot: &mut Value) -> bool {
    let Some(windows) = snapshot.get_mut("windows") else { return true };
    let Some(windows) = windows.as_object_mut().filter(|w| (1..=MAX_WINDOWS + 1).contains(&w.len())) else {
        return false;
    };
    if windows.values().filter(|w| w["closed"] != true).count() > 1 {
        return false;
    }
    for (id, window) in windows {
        if !page_id(id)
            || window.get("partition").is_some_and(|v| !v.as_str().is_some_and(page_id))
            || !window["open"].is_array()
            || window.get("closed").is_some_and(|v| v != true)
        {
            return false;
        }
        window["time"] = json!(jiff::Timestamp::now().as_millisecond());
    }
    true
}

#[test]
fn replacement_retires_stale_page_before_evicting_any_live_page() {
    let key = |n: usize| format!("rune-{n:032x}");
    let count = MAX_WINDOWS;
    let mut state = json!({});
    for i in 0..count {
        state["windows"][key(i)] = json!({"time":i,"open":[{"key":i.to_string()}]});
    }
    for i in count..count * 2 {
        state["windows"][key(i)] = json!({"time":i,"open":[]});
    }
    compact_windows(&mut state);
    assert_eq!(state["windows"].as_object().unwrap().len(), count);
    assert_eq!(state["windows"][key(0)]["open"][0]["key"], "0");
    let mut patch = json!({"windows":{
        (key(count-1)):{"closed":true,"open":[]},
        (key(count)):{"open":[{"key":"new"}]}
    }});
    assert!(admit_window(&mut patch));
    let mut next = super::document::merge(&state, &patch);
    compact_windows(&mut next);
    let live = &next["windows"];
    assert_eq!(live[key(0)]["open"][0]["key"], "0");
    assert_eq!(live[key(count)]["open"][0]["key"], "new");
}

pub(super) fn compact_windows(snapshot: &mut Value) {
    let Some(windows) = snapshot.get_mut("windows").and_then(Value::as_object_mut) else { return };
    windows.retain(|_, row| row["closed"] == true || row["open"].as_array().is_some_and(|tabs| !tabs.is_empty()));
    // Keep a bounded set of departure markers: a PATCH still in flight at
    // pagehide merges into the marker and cannot reopen the departed page.
    for closed in [true, false] {
        let mut keys: Vec<_> = windows
            .iter()
            .filter(|(_, row)| (row["closed"] == true) == closed)
            .map(|(key, row)| (row["time"].as_i64().unwrap_or_default(), key.clone()))
            .collect();
        keys.sort_unstable_by(|a, b| b.cmp(a));
        for (_, key) in keys.into_iter().skip(MAX_WINDOWS) {
            windows.remove(&key);
        }
    }
}

pub(super) fn combine_windows(snapshot: &mut Doc, own: bool) {
    snapshot.remove("trackedPages");
    snapshot.remove("windowCapacityAvailable");
    let Some(Value::Object(windows)) = snapshot.remove("windows") else { return };
    let mut entries = Doc::new();
    let mut tracked = Doc::new();
    for (id, window) in windows.iter().filter(|(_, w)| w["closed"] != true) {
        if own {
            tracked.insert(id.clone(), window["partition"].clone());
        }
        for row in window["open"].as_array().into_iter().flatten() {
            if let Some(key) = row["key"].as_str() {
                entries.insert(key.to_owned(), row.clone());
            }
        }
    }
    if own {
        snapshot.insert("windowCapacityAvailable".into(), Value::Bool(tracked.len() < MAX_WINDOWS));
        snapshot.insert("trackedPages".into(), Value::Object(tracked));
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
        combine_windows(&mut view, true);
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
