mod bridge_contract;
mod frame_lifecycle;
mod input_and_snapshot;
mod live_concurrency;

use super::{AutomationBridge, HostIdentity, UiTask, WindowDispatcher};
use std::{
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

fn test_identity() -> HostIdentity {
    HostIdentity {
        native_identity: "rune:0123456789abcdef".into(),
        run_id: "run-test-1".into(),
    }
}

fn future() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn never_cancelled() -> bool {
    false
}

fn extract_ref(line: &str) -> Option<String> {
    let start = line.find("[e")? + 1;
    let end = line[start..].find(']')? + start;
    Some(line[start..end].to_owned())
}

struct SyncStateDispatcher {
    tx: Mutex<Option<mpsc::Sender<UiTask>>>,
    worker: Mutex<Option<thread::JoinHandle<()>>>,
}

impl SyncStateDispatcher {
    /// Dispatcher mirroring Rune's live `update_if(true) -> Gate::Draw -> on_frame_drawn` loop
    /// by republishing `a11y` whenever a dispatched task returns `true`.
    fn with_static_frame(
        bridge: Arc<AutomationBridge>,
        a11y: rune::rune_json::Value,
        focused_key: Option<String>,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<UiTask>();
        let worker = thread::spawn(move || {
            let mut state = crate::init();
            while let Ok(task) = rx.recv() {
                let mut ui_tx = rune::Tx::default();
                if task(&mut state, &mut ui_tx) {
                    bridge.publish_accessibility_frame(&a11y, focused_key.clone());
                }
            }
        });
        Self {
            tx: Mutex::new(Some(tx)),
            worker: Mutex::new(Some(worker)),
        }
    }
}

impl Drop for SyncStateDispatcher {
    fn drop(&mut self) {
        self.tx.lock().unwrap().take();
        if let Some(worker) = self.worker.lock().unwrap().take() {
            let _ = worker.join();
        }
    }
}

impl WindowDispatcher for SyncStateDispatcher {
    fn dispatch(&self, f: UiTask) -> bool {
        self.tx
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|tx| tx.send(f).is_ok())
    }
}
