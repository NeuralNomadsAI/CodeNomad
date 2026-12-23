//! Tells the open windows which Missions changed, whoever changed them.
use serde_json::json;

use super::{Record, with};
use crate::App;

pub(super) async fn publish(app: &App, record: &Record) {
    let Ok(changes) = with(record, |store| store.changes()).await else { return };
    if changes.is_empty() {
        return;
    }
    let windows: Vec<_> = app.inner.lock().unwrap().workspaces.iter().map(|workspace| workspace.id).collect();
    for (mission, root, revision) in changes {
        let event = json!({
            "type": "rpc.codenomad.missions.changed",
            "data": { "missionID": mission, "rootID": root, "revision": revision },
        });
        for window in &windows {
            app.emit_instance_event(*window, &event, None);
        }
    }
}
