//! `preview.targets` and `preview.hold`: the project tabs an agent may choose to show a preview in.
use super::{AutomationBridge, HostIdentity, actions, dispatch};
use crate::State;
use serde_json::{Value, json};
use std::{
    any::Any,
    sync::mpsc,
    time::{Duration, Instant},
};

/// What the preview answers, given by the application.
#[derive(Clone, Copy)]
pub(crate) struct PreviewHooks {
    pub(crate) tabs: fn(&State, &str, &[&str]) -> Vec<Value>,
    pub(crate) hold: fn(&mut State, &str, &str, &str) -> bool,
    pub(crate) hold_for: Duration,
}

pub(super) fn handle(
    bridge: &AutomationBridge,
    method: &str,
    params: &Value,
    identity: &HostIdentity,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Value {
    // A `windowInstance` in `params` must still be this window.
    if let Err(error) = bridge.verify_target(identity, params) {
        return error;
    }
    let (Some(window), Some(dispatcher)) = (bridge.active_window(), bridge.dispatcher()) else {
        return actions::target_error("CodeNomad window is unavailable");
    };
    let (tx, rx) = mpsc::sync_channel(1);
    let params = params.clone();
    let run = identity.run_id.clone();
    let session = params["sessionID"].as_str().unwrap_or_default().to_owned();
    let queued = if method == "preview.hold" {
        dispatcher.dispatch(Box::new(move |s: &mut dyn Any, ui: &mut rune::Tx| {
            let held = s.downcast_mut::<State>().is_some_and(|s| {
                let hooks = s.preview_automation;
                // The next turn after the request expires releases a hold nothing else keeps.
                ui.wake_after(hooks.hold_for);
                let tab = params["tab"].as_str().unwrap_or_default();
                let workspace = params["workspace"].as_str().unwrap_or_default();
                (hooks.hold)(s, &session, tab, workspace)
            });
            let _ = tx.try_send(json!({ "held": held }));
            true
        }))
    } else {
        dispatcher.read_layout(Box::new(move |s: &dyn Any| {
            let workspaces: Vec<_> = params["workspaces"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let tabs = s.downcast_ref::<State>().map_or_else(Vec::new, |s| {
                (s.preview_automation.tabs)(s, &session, &workspaces)
            });
            let _ = tx.try_send(json!({
                "runId": run,
                "windowInstance": window.window_instance,
                "focused": window.focused,
                "host": super::http_channel::this_computer(),
                "tabs": tabs,
            }));
        }))
    };
    let deadline = expires.min(Instant::now() + dispatch::UI_DISPATCH_TIMEOUT);
    queued
        .then(|| dispatch::wait_channel(&rx, deadline, cancelled))
        .flatten()
        .unwrap_or_else(|| actions::action_error("CodeNomad window did not answer in time"))
}
