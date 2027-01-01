//! Server metadata probing and identity attestation.
use super::{Backend, Result, require_success};
use serde_json::Value;

impl Backend {
    async fn probe_server_meta(&self, attest: bool) -> Result<(String, bool, u64, Value)> {
        let (generation, seq, drop_epoch) = self.client.begin_meta_probe();
        let request = self
            .client
            .get(format!("{}api/meta", self.base))
            .header(reqwest::header::CACHE_CONTROL, "no-store");
        #[cfg(target_arch = "wasm32")]
        let request = request.fetch_cache_no_store();
        let response = request.send().await?;
        let status = response.status();
        let response = if self.client.relayed() && status == reqwest::StatusCode::BAD_GATEWAY {
            crate::settings::servers::check_relayed_response(self, response, true).await?
        } else {
            response
        };
        let response = match require_success(response) {
            Ok(response) => response,
            Err(err) => {
                if self.client.server_identity().is_some()
                    && !status.is_server_error()
                    && status != reqwest::StatusCode::REQUEST_TIMEOUT
                    && status != reqwest::StatusCode::TOO_MANY_REQUESTS
                {
                    self.client.revoke_server_attestation_at(generation, seq);
                }
                if self.client.relayed()
                    && let Some(relay) =
                        crate::settings::servers::relay_response_failure(status, None, true)
                {
                    return Err(Box::new(relay));
                }
                return Err(err);
            }
        };
        let meta = match crate::backend::read_json(response).await {
            Ok(meta) => meta,
            Err(err) => {
                if self.client.server_identity().is_some() {
                    self.client.revoke_server_attestation_at(generation, seq);
                }
                return Err(err);
            }
        };
        let id = match server_id(&meta) {
            Ok(id) => id,
            Err(err) => {
                if self.client.server_identity().is_some() {
                    self.client.revoke_server_attestation_at(generation, seq);
                }
                return Err(err);
            }
        };
        let capabilities: Vec<String> = meta["capabilities"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let accepted = self.client.observe_server_meta_at(
            &id,
            capabilities,
            meta["system"]["platform"].as_str(),
            generation,
            seq,
            attest,
        );
        Ok((id, accepted, drop_epoch, meta))
    }

    pub async fn server_id(&self) -> Result<String> {
        self.probe_server_meta(false).await.map(|(id, ..)| id)
    }

    pub async fn attest_server(&self) -> Result<String> {
        self.attest_server_meta().await.map(|(id, _)| id)
    }

    pub async fn attest_server_meta(&self) -> Result<(String, Value)> {
        self.client.require_attestation();
        for attempt in 0..4 {
            let (id, accepted, drop_epoch, meta) = self.probe_server_meta(true).await?;
            if self
                .client
                .server_identity()
                .is_some_and(|current| current != id)
            {
                return Err("Server identity changed".into());
            }
            if !accepted {
                // Re-probe when a concurrent voluntary stream handoff (such as switching sessions)
                // advances drop_generation without a transport drop or identity mismatch.
                if attempt < 3
                    && self.client.stream_drop_epoch() == drop_epoch
                    && !self.client.server_identity_mismatch()
                {
                    continue;
                }
                return Err("Transport changed during server attestation".into());
            }
            self.client.mark_drop_epoch_attested(drop_epoch);
            return Ok((id, meta));
        }
        Err("Transport changed during server attestation".into())
    }
}

fn server_id(data: &Value) -> Result<String> {
    let id = data["serverId"].as_str().ok_or("invalid server identity")?;
    if data["apiContract"].as_u64() != Some(1)
        || id.trim().is_empty()
        || !crate::within_utf16_units(id, 512)
        || id.chars().any(char::is_control)
    {
        return Err("invalid server identity".into());
    }
    Ok(id.to_owned())
}
