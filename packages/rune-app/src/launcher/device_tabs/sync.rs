use super::{History, device, saved_server};
use crate::{State, settings};
use codenomad_client::{
    TryRecvError, bounded,
    runtime::Instant,
    settings::{Owner, PatchOutcome},
};
use serde_json::{Value, json};
use std::time::Duration;

fn client_os() -> &'static str {
    #[cfg(target_arch = "wasm32")]
    {
        static OS: std::sync::OnceLock<&str> = std::sync::OnceLock::new();
        OS.get_or_init(|| match crate::platform::diagnostics::os() {
            "Android" => "android",
            "iOS" | "iPadOS" => "ios",
            _ => "web",
        })
    }
    #[cfg(not(target_arch = "wasm32"))]
    std::env::consts::OS
}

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
    let os = client_os();
    // Desktop mode can mask the phone OS. Keep the platform that this
    // pairing already reported, including after a browser reload.
    #[cfg(target_arch = "wasm32")]
    let os = if os == "web" && super::paired(l) {
        let prefs = s.settings.shared.borrow();
        match prefs
            .saved(Owner::State)
            .and_then(|state| state["deviceTabs"]["mobile"]["os"].as_str())
        {
            Some("android") => "android",
            Some("ios") => "ios",
            _ => os,
        }
    } else {
        os
    };
    let publish_open = matches!(os, "android" | "ios")
        && super::paired(l)
        && (!cfg!(target_arch = "wasm32") || host.client.supports("device-tab-windows"));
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
    if os != "web" {
        patch["os"] = os.into();
    }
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
    crate::platform::spawn(async move {
        #[cfg(target_arch = "wasm32")]
        if patch.get("windows").is_some() {
            let page = crate::platform::storage::tab_publisher(&host.client_id);
            if let Ok(value) = crate::platform::storage::register_page(page).await
                && let Some(partition) = value.as_string()
            {
                patch["windows"][page]["partition"] = partition.into();
            }
        }
        let result = Owner::State
            .patch(&host, &json!({"deviceTabs":{(id):patch}}), false)
            .await;
        #[cfg(target_arch = "wasm32")]
        let result = reconcile_pages(&host, result).await;
        let _ = out.send(result).await;
        wake();
    });
    true
}

#[cfg(target_arch = "wasm32")]
async fn reconcile_pages(host: &crate::backend::Backend, result: PatchOutcome) -> PatchOutcome {
    let PatchOutcome::Applied(state) = &result else {
        return result;
    };
    let Some(peers) = state["deviceTabs"]["mobile"]["trackedPages"].as_object() else {
        return result;
    };
    let page = crate::platform::storage::tab_publisher(&host.client_id);
    let Some(partition) = peers.get(page).filter(|v| v.is_string()) else {
        return result;
    };
    if peers.len() < 2 {
        return result;
    }
    let Ok(live) = crate::platform::storage::live_pages().await else {
        return result;
    };
    let live = js_sys::Array::from(&live);
    if !live.includes(&page.into(), 0) {
        return result;
    }
    let mut windows = serde_json::Map::new();
    for (id, owner) in peers {
        if owner == partition && !live.includes(&id.as_str().into(), 0) {
            windows.insert(id.clone(), json!({"closed":true,"open":[]}));
        }
    }
    if windows.is_empty() {
        return result;
    }
    Owner::State
        .patch(
            host,
            &json!({"deviceTabs":{"mobile":{"windows":windows}}}),
            false,
        )
        .await
}
