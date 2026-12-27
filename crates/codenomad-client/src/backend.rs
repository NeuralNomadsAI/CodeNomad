mod auth;
mod errors;
mod fence;
mod prompt;
mod response;
mod window;

pub use auth::AuthStatus;
pub use errors::SessionError;
pub(crate) use errors::SessionErrorTable;
pub(crate) use fence::{
    ColdPlacementChanged, ReadProof, WindowMetadata, history_stamp, history_stamp_header,
};
pub use fence::{
    FAST_TAIL_LIMIT, HistoryFence, PrefetchedTailPage, PrefetchedWindowOutcome,
    PrefetchedWindowPage, WindowFence,
};
#[cfg(target_arch = "wasm32")]
pub(crate) use prompt::PRE_DISPATCH_HEADER;
pub(crate) use prompt::classify_http_error;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use prompt::send_prompt_with_idle_timeout;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use prompt::{before_dispatch, send_transport_error};
pub use response::read_json;
pub(crate) use response::{
    OversizedResponse, optional_route, read_bytes_limited, read_error_text, read_json_limited,
    read_json_typed_limited, route_not_found,
};

use crate::history::Result;
use crate::http::Http;
use serde_json::Value;

pub const HISTORY_PLACEMENT_HEADER: &str = "x-codenomad-history-placement";

#[derive(Clone)]
pub struct Backend {
    pub client: Http,
    pub base: String,
    pub workspace: String,
    pub session: String,
    pub session_directory: Option<String>,
    pub client_id: String,
    pub fresh_mode: bool,
}
impl std::fmt::Debug for Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CodeNomadConnection")
    }
}
pub(crate) fn percent_encode_header(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

impl Backend {
    /// The local host's base: a saved server's relay base without its `api/backends/<id>/`.
    pub fn host_base(&self) -> &str {
        if !self.client.relayed() {
            return &self.base;
        }
        self.base
            .rfind("api/backends/")
            .map_or(self.base.as_str(), |at| &self.base[..at])
    }

    /// Whether both bindings are the same live connection to the same trusted server.
    pub fn same_authority(&self, other: &Self) -> bool {
        let trusted = |backend: &Self| {
            !backend.client.attestation_revoked() && !backend.client.server_identity_mismatch()
        };
        self.base == other.base
            && trusted(self)
            && trusted(other)
            && self.client.server_identity() == other.client.server_identity()
            && self.client.same_connection(&other.client)
    }

    pub fn same_session_scope(&self, other: &Self) -> bool {
        self.base == other.base
            && self.workspace == other.workspace
            && self.session == other.session
            && self.client.same_connection(&other.client)
    }

    pub fn same_checkout(&self, next: &Self) -> bool {
        self.base == next.base
            && self.workspace == next.workspace
            && self.session_directory.is_some()
            && self.session_directory == next.session_directory
            && self.client.same_connection(&next.client)
    }

    /// Whether `next` reaches this trusted server again. The former connection is revoked as soon as
    /// its stream drops, so only a mismatch disqualifies it.
    pub fn same_server(&self, next: &Self) -> bool {
        let server = self.client.server_identity();
        !self.client.server_identity_mismatch()
            && !next.client.server_identity_mismatch()
            && !next.client.attestation_revoked()
            && server.is_some()
            && server == next.client.server_identity()
    }

    /// Whether `next` binds this conversation again. A replaced server gives the folder a new ID.
    pub fn same_conversation(&self, next: &Self) -> bool {
        self.same_server(next) && !self.session.is_empty() && self.session == next.session
    }

    pub fn record_message_created(&self, message_id: &str, created_ms: u64) {
        self.client
            .record_message_created(&self.session, message_id, created_ms);
    }

    pub fn record_message_created_if_absent(&self, message_id: &str, created_ms: u64) {
        self.client
            .record_message_created_if_absent(&self.session, message_id, created_ms);
    }

    pub fn message_created(&self, message_id: &str) -> Option<u64> {
        self.client.message_created(&self.session, message_id)
    }

    pub fn record_message_meta(&self, message_id: &str, meta: crate::http::MessageAgentMeta) {
        self.client
            .record_message_meta(&self.session, message_id, meta, true);
    }

    pub fn record_message_meta_if_absent(
        &self,
        message_id: &str,
        meta: crate::http::MessageAgentMeta,
    ) {
        self.client
            .record_message_meta(&self.session, message_id, meta, false);
    }

    pub fn message_meta(&self, message_id: &str) -> Option<crate::http::MessageAgentMeta> {
        self.client.message_meta(&self.session, message_id)
    }

    pub(crate) fn extract_message_meta(row: &Value) -> Option<crate::http::MessageAgentMeta> {
        let bounded = |v: &Value, max: usize| {
            v.as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= max)
                .map(str::to_owned)
        };
        let model = row.get("model").filter(|v| v.is_object());
        let meta = crate::http::MessageAgentMeta {
            agent: bounded(&row["agent"], 128).or_else(|| bounded(&row["mode"], 128)),
            provider_id: model
                .and_then(|m| bounded(&m["providerID"], 256))
                .or_else(|| bounded(&row["providerID"], 256)),
            model_id: model
                .and_then(|m| bounded(&m["id"], 256).or_else(|| bounded(&m["modelID"], 256)))
                .or_else(|| bounded(&row["modelID"], 256)),
            variant: model
                .and_then(|m| bounded(&m["variant"], 128))
                .or_else(|| bounded(&row["variant"], 128)),
        };
        (!meta.is_empty()).then_some(meta)
    }

    pub fn set_window_filter(&self, filter: Option<String>) {
        self.client.set_window_filter(filter);
    }

    pub fn window_filter(&self) -> Option<String> {
        self.client.window_filter()
    }

    pub async fn background(&self) -> Result<()> {
        self.client
            .post(format!(
                "{}workspaces/{}/instance/api/session/{}/background",
                self.base, self.workspace, self.session
            ))
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }
}

#[cfg(test)]
mod session_error_tests;
