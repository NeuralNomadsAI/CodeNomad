//! Bundled plugin lifecycle, after the reference `DesktopPluginLifecycle`,
//! `prepareDesktopPluginPresence` and `provisionDesktopPlugins`.
//!
//! Every OpenCode connection provisions: at start when the endpoint is already
//! known, before a discovered connection's first use (`prepare`), then each time
//! the native event stream (re)connects (`connected`, called by `events::bridge`). Its
//! discovery root is read again on that connection; an installation already
//! retained for that root is reused (one backend lease per namespace), a new
//! root gets its own installation. A failed attempt is retried by the next
//! connection only; each distinct failure is logged once until a success.
//! Leases carry this backend's requests in the unified `codenomad` lease:
//! agents and skills of enabled panel scripts (`opencode`), agent memory
//! (`memory: true`), and desktop automation (`automation: true`); rewritten
//! only when they change and otherwise renewed every two seconds.

mod lease;
mod provisioning;
mod readiness_gate;
mod retire;
mod runtime;
mod sync;
mod sync_schedule;

pub use lease::{init_agents, refresh_agents};
pub use provisioning::prepare;
#[cfg(test)]
pub(crate) use readiness_gate::{TestReadinessGuard, install_test_readiness_lease};
pub use readiness_gate::{
    check_cached_ready, has_ready_lease, has_strict_ready_lease, invalidate_cached_ready, provisioning_active,
    ready_at, ready_strict_at,
};
pub use retire::retire_missions;
pub use runtime::{connected, start};

use super::{provision, readiness::Owner};
use crate::App;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

const PRESENCE_INTERVAL: Duration = Duration::from_secs(2);
const READY_WAIT: Duration = Duration::from_secs(15);

struct Installation {
    paths: provision::Paths,
    features: Vec<provision::Installed>,
    written: Vec<String>,
    readiness: Option<Arc<Owner>>,
    ready: Vec<bool>,
    active_sha256: Vec<Option<String>>,
    nudged: Vec<bool>,
    stale: Vec<bool>,
    since: tokio::time::Instant,
}

#[derive(Default)]
struct State {
    active: bool,
    expected: usize,
    installations: Vec<Installation>,
    /// Index of the installation of the current connection's discovery root.
    current: Option<usize>,
    connections: u64,
    reported: HashSet<String>,
    last: Option<String>,
    features: Vec<&'static str>,
    /// The connection already prepared (`pluginPreparations`): one attempt each, again after a failure.
    prepared: Option<Arc<crate::opencode::Endpoint>>,
    /// Deduplicated in-flight `prepare()` task for a given endpoint so concurrent or timed-out
    /// callers share one flight instead of piling tasks behind `SERIAL`.
    preparing: Option<(Arc<crate::opencode::Endpoint>, Arc<Notify>)>,
    /// Lifecycle shutdown token so detached `prepare()` flights cancel discovery immediately on stop.
    stop: Option<CancellationToken>,
    /// Leases whose immediate rollback disposal failed (e.g. Windows sharing violation), retained so
    /// shutdown retries removing them and reports `incomplete` if any still remain on disk.
    stranded: Vec<Vec<provision::Installed>>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Default::default);
/// Shared-read / exclusive-shutdown gate for plugin lease I/O: concurrent provisioning and
/// independent lease renewals take `read()`, while shutdown disposal takes `write()` after
/// clearing `STATE.active` so no in-flight install or renewal can strand a lease on disk.
static LEASE_IO: std::sync::RwLock<()> = std::sync::RwLock::new(());
static CONNECTED: Notify = Notify::const_new();
/// The extensions' agents and skills, or the OpenCode connection, changed.
pub static AGENTS_CHANGED: Notify = Notify::const_new();
/// One provisioning attempt at a time, from a connection's acquirer or from the stream.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn status(app: &App, state: &State) -> (u64, std::path::PathBuf, Vec<u8>) {
    let current = state.current.map(|i| &state.installations[i]);
    let features: Vec<Value> = current
        .map(|i| {
            i.features
                .iter()
                .enumerate()
                .map(|(idx, f)| {
                    json!({
                        "feature": f.feature,
                        "sha256": f.sha256,
                        "activeSha256": i.active_sha256[idx],
                        "provider": f.provider,
                        "entry": f.entry,
                        "lease": f.lease.file_name().map(|n| n.to_string_lossy().into_owned()),
                        "ready": i.ready[idx],
                        "stale": i.stale[idx],
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let state_name = if !state.active {
        "stopped"
    } else if current.is_some() {
        "provisioned"
    } else {
        "failed"
    };
    let doc = json!({"version":1,"state":state_name,"pid":std::process::id(),"expected":state.expected,
        "connections":state.connections,"namespaces":state.installations.len(),
        "discovery":current.map(|i|&i.paths.config),"features":features,"error":state.last});
    let seq = NEXT_STATUS_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    (seq, app.data.join("plugin-provision.json"), doc.to_string().into_bytes())
}

static NEXT_STATUS_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static STATUS_WRITE: Mutex<u64> = Mutex::new(0);

async fn write_status((seq, path, bytes): (u64, std::path::PathBuf, Vec<u8>)) {
    let _ = tokio::task::spawn_blocking(move || {
        let mut last = STATUS_WRITE.lock().unwrap();
        if seq < *last {
            return;
        }
        *last = seq;
        let _ = crate::fs_util::private_io::write_private(&path, &bytes);
    })
    .await;
}
