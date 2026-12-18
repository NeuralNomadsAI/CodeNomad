use super::{
    ServersSupport, Status, logging, platform,
    remote::Admission,
    remote_tests::{
        Harness, MockReply, RecordedRequest, click, pump_until, read_http_request, render_harness,
        seed_prefs, send_http_reply,
    },
};
use crate::backend::Backend;
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    sync::{Arc, Mutex},
};
use tokio::net::TcpListener;

mod host_support_and_switching;
mod post_admission_auth;
mod post_admission_relay;

fn remote_status_body(version: &str, can_upgrade: bool, can_restart: bool) -> Value {
    json!({
        "state": "ready",
        "serviceState": if can_restart { "restart_available" } else { "ready" },
        "currentVersion": version,
        "daemonVersion": if can_restart { "2.4.0" } else { version },
        "latestVersion": if can_upgrade { "2.5.0" } else { version },
        "minimumVersion": "2.2.3",
        "recommendedVersion": "2.4.2",
        "updateAvailable": can_upgrade,
        "canUpgrade": can_upgrade,
        "binaryPath": "/opt/remote/opencode",
        "canRestart": can_restart,
        "canReload": false
    })
}
