//! The Missions plugin of an older CodeNomad leaves OpenCode once this server runs the Missions.
use crate::{Shared, bundled_plugins::provision};

pub(super) const MISSIONS: &str = "missions";

/// OpenCode unloads the plugin when its entry disappears. The other plugin stays.
pub async fn retire_missions(app: &Shared, endpoint: &crate::opencode::Endpoint) -> Result<(), String> {
    let paths = provision::discovery_at(app, endpoint).await?;
    tokio::task::spawn_blocking(move || provision::retire_shims(&paths, &[MISSIONS]).map_err(|err| err.to_string()))
        .await
        .map_err(|err| err.to_string())?
}
