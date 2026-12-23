//! The Missions plugin leaves OpenCode once this server runs the Missions.
use super::{LEASE_IO, SERIAL, STATE};
use crate::{Shared, bundled_plugins::provision};

pub(super) const MISSIONS: &str = "missions";

/// OpenCode unloads the plugin when its entry disappears. The other plugin stays.
pub async fn retire_missions(app: &Shared, endpoint: &crate::opencode::Endpoint) -> Result<(), String> {
    let paths = provision::discovery_at(app, endpoint).await?;
    let _serial = SERIAL.lock().await;
    tokio::task::spawn_blocking(move || {
        let _io = LEASE_IO.write().unwrap();
        let mut left = Vec::new();
        {
            let mut state = STATE.lock().unwrap();
            state.features.retain(|feature| *feature != MISSIONS);
            state.expected = state.features.len();
            for installation in &mut state.installations {
                while let Some(index) = installation.features.iter().position(|f| f.feature == MISSIONS) {
                    left.push(installation.features.remove(index));
                    installation.written.remove(index);
                    installation.ready.remove(index);
                    installation.active_sha256.remove(index);
                    installation.nudged.remove(index);
                    installation.stale.remove(index);
                }
            }
        }
        provision::retire_shims(&paths, &[MISSIONS]).map_err(|err| err.to_string())?;
        provision::dispose_checked(&left).map_err(|err| err.to_string())
    })
    .await
    .map_err(|err| err.to_string())?
}
