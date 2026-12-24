//! Tells of a committed cleanup: this server's windows at once, and the other CodeNomad servers on
//! the same OpenCode through one of its spaces, which each follows on its event stream.
use crate::{
    App,
    opencode::{Endpoint, Native},
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};
use tokio::sync::broadcast;

/// One key, so that a database keeps one row.
pub(crate) const SPACE: &str = "codenomad.session-pruning";
const KEY: &str = "pruned";
/// Names this server in what it writes, so that it ignores its own.
static SERVER: LazyLock<String> = LazyLock::new(|| uuid::Uuid::new_v4().simple().to_string());

/// What this server removed, for its own event stream.
pub struct Committed(pub(crate) broadcast::Sender<Value>);

impl Default for Committed {
    fn default() -> Self {
        Self(broadcast::channel(64).0)
    }
}

/// The event windows follow for a committed cleanup.
fn event(directory: &str, data: &Value) -> Value {
    json!({
        "id": format!("evt_{}", uuid::Uuid::new_v4().simple()),
        "created": jiff::Timestamp::now().as_millisecond(),
        "type": "rpc.codenomad.session-pruning.pruned",
        "location": { "directory": directory },
        "data": data,
    })
}

/// `data` names the session in `directory` and one message cleaned there.
pub(crate) fn announce(app: &App, endpoint: &Arc<Endpoint>, directory: &str, data: Value) {
    let _ = app.events.committed.0.send(event(directory, &data));
    let value = json!({ "server": *SERVER, "directory": directory, "data": data }).to_string();
    let (native, endpoint) = (app.native.clone(), Arc::clone(endpoint));
    // Not awaited: a cleanup committed is done whether or not the others hear of it.
    tokio::spawn(async move {
        let change = json!({ "changes": [{ "space": SPACE, "key": KEY, "value": value }] });
        let _ = post(&native, &endpoint, "write", &change).await;
    });
}

/// Has the daemon send `stream` what is written in the space from now on.
pub(crate) async fn follow(native: Native, endpoint: Arc<Endpoint>, stream: String) {
    let Some(synced) = post(&native, &endpoint, "sync", &json!({ "spaces": [{ "space": SPACE }] })).await else {
        return;
    };
    let Some(cursor) = synced["pages"][0]["cursor"].as_str() else {
        return;
    };
    let spaces = json!({ "stream": stream, "spaces": [{ "space": SPACE, "cursor": cursor }] });
    let _ = post(&native, &endpoint, "subscribe", &spaces).await;
}

/// The event to relay for a change of the space another server wrote.
pub(crate) fn heard(change: &Value) -> Option<Value> {
    if change["type"] != "experimental.space.updated" || change["data"]["key"] != KEY {
        return None;
    }
    let value: Value = serde_json::from_str(change["data"]["value"].as_str()?).ok()?;
    if value["server"] == SERVER.as_str() || !value["data"]["sessionID"].is_string() {
        return None;
    }
    Some(event(value["directory"].as_str()?, &value["data"]))
}

/// One `space.*` request. `Some` when the daemon accepted it.
async fn post(native: &Native, endpoint: &Endpoint, action: &str, body: &Value) -> Option<Value> {
    let mut url = endpoint.url.clone();
    url.path_segments_mut().ok()?.clear().extend(["api", "experimental", "space", action]);
    let response = native
        .client_for(endpoint)
        .post(url)
        .basic_auth("opencode", Some(&endpoint.password))
        .timeout(Duration::from_secs(10))
        .json(body)
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    // `subscribe` answers without a body.
    Some(response.json().await.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_relays_what_another_wrote_and_not_its_own() {
        let change = |server: &str| {
            let value = json!({ "server": server, "directory": "/repo", "data": { "sessionID": "s" } });
            json!({ "type": "experimental.space.updated", "data": { "key": KEY, "value": value.to_string() } })
        };
        assert!(heard(&change(&SERVER)).is_none());
        assert_eq!(heard(&change("another")).unwrap()["data"]["sessionID"], "s");
    }
}
