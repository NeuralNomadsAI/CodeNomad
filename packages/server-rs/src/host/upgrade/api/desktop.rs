//! The desktop application owns the offer, verification, window shutdown and relaunch.
use super::{
    Duration, Json, Response, Shared, ShutdownIntent, State, Status, Value, json, no_store_json, reserve_update,
};

#[derive(serde::Deserialize)]
pub(super) struct Offer {
    feed: String,
    version: String,
}

pub(super) async fn check(State(app): State<Shared>) -> Response {
    request(&app, Value::Null, 30).await
}

pub(super) async fn apply(State(app): State<Shared>, Json(offer): Json<Offer>, intent: ShutdownIntent) -> Response {
    let guard = match reserve_update(&intent) {
        Ok(guard) => guard,
        Err(response) => return response,
    };
    // A disconnect must not release the restart lock. The window renews the
    // three-minute idle deadline as the staged file grows.
    tokio::spawn(async move {
        let _guard = guard;
        request(&app, json!({"feed":offer.feed, "version":offer.version}), 180).await
    })
    .await
    .unwrap_or_else(|_| failed())
}

async fn request(app: &Shared, params: Value, seconds: u64) -> Response {
    if !app.automation_pins.desktop_update_available() {
        return no_store_json(Status::CONFLICT, json!({"code":"desktop_unavailable"}));
    }
    match app.automation_pins.desktop_update(params, Duration::from_secs(seconds)).await {
        Ok(value) => no_store_json(Status::OK, value),
        Err(code) if matches!(code.as_str(), "offer_changed" | "update_in_progress" | "desktop_unavailable") => {
            no_store_json(Status::CONFLICT, json!({"code":code}))
        }
        Err(reason) => {
            crate::host::log_file::error("upgrade", &format!("Desktop update failed: {reason}"));
            failed()
        }
    }
}

fn failed() -> Response {
    no_store_json(Status::BAD_GATEWAY, json!({"code":"update_failed"}))
}
