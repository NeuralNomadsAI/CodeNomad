//! Hex local installation inspection and non-blocking background preparation (download, resume,
//! SHA-256 verification, receipt publishing), matching `packages/desktop-speech/hex-cache.mjs`.
mod download;
mod inspect;
mod pipeline;
mod storage;
#[cfg(test)]
mod tests;

use codenomad_client::Receiver;

pub use inspect::inspect_capabilities;
pub use pipeline::prepare;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HexComponent {
    Engine,
    Model,
    Vad,
}

impl HexComponent {
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Engine => "settings.speech.device.component.engine",
            Self::Model => "settings.speech.device.component.model",
            Self::Vad => "settings.speech.device.component.vad",
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Engine => "engine",
            Self::Model => "model",
            Self::Vad => "vad",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HexPlanPart {
    pub component: HexComponent,
    pub download_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HexPlan {
    pub id: String,
    pub missing: Vec<HexPlanPart>,
}

impl HexPlan {
    pub fn total_bytes(&self) -> u64 {
        self.missing.iter().map(|p| p.download_bytes).sum()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HexCapabilitiesState {
    Ready,
    NeedsPreparation(HexPlan),
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HexPreparePhase {
    Starting,
    Downloading {
        downloaded_bytes: u64,
        total_bytes: u64,
    },
    Verifying,
    Stopping,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HexPrepareError {
    PlanChanged,
    Busy,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HexPrepareEvent {
    Phase(HexPreparePhase),
    Prepared,
    Cancelled,
    Error(HexPrepareError),
}

pub(crate) fn allowed_artifact_url(url: &reqwest::Url, initial_host: &str) -> bool {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    host == initial_host
        || (initial_host == "huggingface.co"
            && (host.ends_with(".hf.co") || host.ends_with(".huggingface.co")))
}

/// Strips Windows verbatim prefixes (`\\?\` and `\\?\UNC\`) before lowercasing so the
/// cache lock port matches Node's `realpathSync(root).toLowerCase()` across Electron/Tauri/Rune.
pub(crate) fn normalize_lock_spelling(raw: &str, is_windows: bool) -> String {
    if !is_windows {
        return raw.to_owned();
    }
    let stripped = if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.to_owned()
    };
    stripped.to_ascii_lowercase()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunError {
    Cancelled,
    Prepare(HexPrepareError),
}

impl From<HexPrepareError> for RunError {
    fn from(err: HexPrepareError) -> Self {
        Self::Prepare(err)
    }
}

fn is_cancelled(cancel: &Receiver<()>) -> bool {
    super::super::is_shutting_down() || cancel.is_closed() || !cancel.is_empty()
}
