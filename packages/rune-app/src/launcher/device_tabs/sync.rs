use super::{History, device, saved_server};
use crate::{State, settings};
use codenomad_client::{
    TryRecvError, bounded,
    runtime::Instant,
    settings::{Owner, PatchOutcome},
};
use serde_json::{Value, json};
use std::time::Duration;

impl History {
    fn retry_later(&mut self) {
        self.open = None;
        self.revision = None;
        let trailing = std::mem::replace(&mut self.pending, std::mem::take(&mut self.sent));
        for row in trailing {
            self.queue(row);
        }
        let delay = self.retry.map_or(3, |(_, secs)| (secs * 2).min(60));
        self.retry = Some((Instant::now() + Duration::from_secs(delay), delay));
    }
}

pub(in crate::launcher) fn own_recent_times(
    s: &State,
    l: &super::Launcher,
    key: &str,
) -> (u64, u64) {
    let prefs = s.settings.shared.borrow();
    let mut times: std::collections::HashMap<&str, u64> = std::collections::HashMap::new();
    if let Some(rows) = prefs
        .saved(Owner::State)
        .and_then(|v| v["deviceTabs"][device(l)]["rows"].as_object())
    {
        for (id, row) in rows {
            if let Some(t) = row["time"].as_u64() {
                times.insert(id.as_str(), t);
            }
        }
    }
    if saved_server::host(l).is_some_and(|host| l.device_tabs.owns(host)) {
        for item in l.device_tabs.sent.iter().chain(&l.device_tabs.pending) {
            let Some(id) = item["key"].as_str() else {
                continue;
            };
            if item.get("path").is_some() {
                if let Some(t) = item["time"].as_u64() {
                    times.insert(id, t);
                }
            } else {
                times.remove(id);
            }
        }
    }
    let existing = times.get(key).copied().unwrap_or(0);
    let max_time = times.values().copied().max().unwrap_or(0);
    (existing, max_time)
}

#[test]
fn repeated_disconnects_preserve_newer_removal_and_other_opens() {
    let mut history = History::default();
    history.sent = vec![
        json!({"key":"a","path":"/a"}),
        json!({"key":"b","path":"/b"}),
    ];
    history.queue(json!({"key":"a"}));
    history.retry_later();
    history.sent = std::mem::take(&mut history.pending);
    history.queue(json!({"key":"c","path":"/c"}));
    history.retry_later();
    assert_eq!(
        history.pending,
        vec![
            json!({"key":"b","path":"/b"}),
            json!({"key":"a"}),
            json!({"key":"c","path":"/c"})
        ]
    );
}

pub(super) fn poll(s: &mut State, tx: &mut rune::Tx) -> bool {
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    let Some(host) = saved_server::host(l) else {
        return false;
    };
    // Mobile browsers in desktop mode may report a desktop OS from first use.
    let publish_open = cfg!(mobile)
        || (cfg!(target_arch = "wasm32")
            && super::paired(l)
            && host.client.supports("device-tab-windows"));
    if !publish_open
        && l.device_tabs.pending.is_empty()
        && l.device_tabs.flight.is_none()
        && l.device_tabs.owns(host)
    {
        return false;
    }
    let host = host.clone();
    l.device_tabs
        .bind(settings::ServerOwner::from_backend(&host));
    if !super::supports_history(l, &host) {
        return false;
    }
    let id = device(l);
    let h = &mut l.device_tabs;
    let mut changed = false;
    if let Some(rx) = &h.flight {
        match rx.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Ok(PatchOutcome::Applied(value)) => {
                h.retry = None;
                h.sent.clear();
                s.settings.shared.borrow_mut().apply_device_tabs(&value);
            }
            _ => {
                if h.retry.is_none() {
                    l.error = Some("settings.preferenceSaveFailed");
                }
                h.retry_later();
            }
        }
        h.flight = None;
        changed = true;
    }
    if let Some((retry, _)) = h.retry {
        let prefs = s.settings.shared.borrow();
        if prefs.transport_lost() || !prefs.can_retry() {
            return changed;
        }
        if retry > Instant::now() {
            tx.wake_after(retry.saturating_duration_since(Instant::now()));
            return changed;
        }
    }
    let mut patch = json!({});
    #[cfg(target_arch = "wasm32")]
    if publish_open
        && h.open
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(|open| !open.is_empty())
    {
        let prefs = s.settings.shared.borrow();
        if let Some(snapshot) = prefs
            .saved(Owner::State)
            .and_then(|state| state["deviceTabs"].get(id))
            && snapshot["windowCapacityAvailable"] == true
            && snapshot["trackedPages"]
                .get(crate::platform::storage::tab_publisher(&host.client_id))
                .is_none()
        {
            // A sibling may have displaced this document while the pairing was full.
            h.open = None;
            h.revision = None;
        }
    }
    #[cfg(target_arch = "wasm32")]
    let first_snapshot = h.open.is_none();
    if publish_open
        && let Some(ui) = &s.workspace
        && let Some(server) = host.client.server_identity()
        && let Some((revision, open)) = ui.mobile_open_tabs(server, h.revision)
    {
        h.revision = Some(revision);
        if h.open.as_ref() != Some(&open) {
            #[cfg(target_arch = "wasm32")]
            {
                let page = crate::platform::storage::tab_publisher(&host.client_id);
                patch["windows"][page] = json!({"open":open});
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                patch["open"] = open.clone();
            }
            h.open = Some(open);
        }
    }
    if h.pending.is_empty() && patch.as_object().is_some_and(|p| p.is_empty()) {
        if changed {
            settings::invalidate_state_snapshot(s);
        }
        return changed;
    }
    patch["os"] = super::client_os().into();
    h.sent = std::mem::take(&mut h.pending);
    for item in &h.sent {
        let Some(key) = item["key"].as_str() else {
            continue;
        };
        patch["rows"][key] = if item.get("path").is_some() {
            item.clone()
        } else {
            Value::Null
        };
    }
    let (out, rx) = bounded(1);
    h.flight = Some(rx);
    let wake = l.wake.clone();
    #[cfg(target_arch = "wasm32")]
    let known = s
        .settings
        .shared
        .borrow()
        .saved(Owner::State)
        .and_then(|state| state["deviceTabs"]["mobile"]["trackedPages"].as_object())
        .cloned();
    crate::platform::spawn(async move {
        #[cfg(target_arch = "wasm32")]
        if patch.get("windows").is_some() {
            let page = crate::platform::storage::tab_publisher(&host.client_id);
            if let Ok(value) = crate::platform::storage::register_page(page).await
                && let Some(partition) = value.as_string()
            {
                // Retire missing pages in the same merge that adds the new one.
                // At capacity even a single intervening write can evict a live sibling.
                let peers = if first_snapshot {
                    let Ok(state) = Owner::State.read(&host).await else {
                        let _ = out.send(PatchOutcome::Uncertain).await;
                        wake();
                        return;
                    };
                    state["deviceTabs"]["mobile"]["trackedPages"]
                        .as_object()
                        .cloned()
                } else {
                    known
                };
                patch["windows"][page]["partition"] = json!(partition);
                if let Some(peers) = peers {
                    retire_pages(&mut patch["windows"], page, &partition, peers).await;
                }
            }
        }
        let result = Owner::State
            .patch(&host, &json!({"deviceTabs":{(id):patch}}), false)
            .await;
        let _ = out.send(result).await;
        wake();
    });
    true
}

#[cfg(target_arch = "wasm32")]
async fn retire_pages(
    windows: &mut Value,
    page: &str,
    partition: &str,
    peers: serde_json::Map<String, Value>,
) {
    if !peers
        .iter()
        .any(|(id, owner)| id != page && owner == partition)
    {
        return;
    }
    let Ok(live) = crate::platform::storage::live_pages().await else {
        return;
    };
    let live = js_sys::Array::from(&live);
    if !live.includes(&page.into(), 0) {
        return;
    }
    for (id, owner) in peers {
        if owner == partition && !live.includes(&id.as_str().into(), 0) {
            windows[id] = json!({"closed":true,"open":[]});
        }
    }
}
