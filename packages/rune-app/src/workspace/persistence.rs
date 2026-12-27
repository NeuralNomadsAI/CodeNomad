use super::Snapshot;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
use super::{decode, panel_layout};
#[cfg(not(any(target_arch = "wasm32", mobile)))]
use crate::platform::storage::windows::{ProfileUpdate, RestorePolicy};
use crate::{history::Result, platform::storage::Store};
use codenomad_client::Receiver;
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;

#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(super) async fn load_desktop_snapshot(
    store: &Store,
    directory: &std::path::Path,
    sources: Vec<PathBuf>,
) -> Result<Option<Vec<u8>>> {
    if sources.is_empty() {
        return store.load().await;
    }
    let (bytes, imported) = store
        .load_or_import(move || super::tauri_import::load(&sources))
        .await?;
    if imported
        && let Some(snapshot) = bytes.as_deref().and_then(|bytes| decode(bytes).ok())
        && snapshot.panel_widths.iter().any(Option::is_some)
    {
        let directory = directory.to_owned();
        let _ = tokio::task::spawn_blocking(move || {
            let widths = panel_layout::load_native_with_fallback(&directory, snapshot.panel_widths);
            panel_layout::save_native(&directory, widths);
        })
        .await;
    }
    Ok(bytes)
}

type DecodedPreviewHistory = Vec<(String, codenomad_client::previews::BrowserHistory, u64)>;

type Loaded = (
    Store,
    Option<bool>,
    Result<Option<Snapshot>>,
    [Option<u16>; 2],
    Result<Option<Vec<u8>>>,
    DecodedPreviewHistory,
);

/// Kept until the policy is applied. Retry starts from the same baseline, so edits made
/// after a failed attempt still count as newer than the clear.
#[cfg(not(any(target_arch = "wasm32", mobile)))]
struct UnappliedPolicy {
    policy: RestorePolicy,
    baseline: Option<(u64, u64, u64)>,
    preview_history_base: u64,
}

pub(super) struct Persistence {
    pub loading: bool,
    pub restore_enabled: bool,
    pub restore_read_error: bool,
    pub mutating: bool,
    pub read_error: bool,
    pub write_error: bool,
    pub unbacked: bool,
    pub file_draft_error: bool,
    pub file_draft_read_error: bool,
    pub partial: bool,
    /// Web only: the browser refused the bytes of the attachments of a saved draft.
    pub draft_blobs_failed: bool,
    pub store: Option<Store>,
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    pub(super) profile_policy: Option<RestorePolicy>,
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    resetting_profile: Option<Receiver<Result<ProfileUpdate>>>,
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    unapplied_policy: Option<UnappliedPolicy>,
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    reactivated: bool,
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    cleared_transcripts: Option<bool>,
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    cleared_preview_history: bool,
    #[cfg(not(target_arch = "wasm32"))]
    layout_dir: Option<PathBuf>,
    #[cfg(not(target_arch = "wasm32"))]
    panel_widths_pending: Option<[Option<u16>; 2]>,
    #[cfg(not(target_arch = "wasm32"))]
    saving_panel_widths: Option<Receiver<[Option<u16>; 2]>>,
    loaded: Option<Receiver<Result<Loaded>>>,
    loaded_preview_history: Option<DecodedPreviewHistory>,
    retrying_file_drafts: Option<Receiver<Result<Option<Vec<u8>>>>>,
    saving: Option<(u64, Receiver<(u64, Result<bool>)>)>,
    saving_preview_history: Option<(u64, Receiver<(u64, Result<bool>)>)>,
    #[cfg(not(target_arch = "wasm32"))]
    saving_file_drafts: Option<(u64, Receiver<(u64, bool)>)>,
    saved: u64,
    saved_preview_history: u64,
    attempted_preview_history: u64,
    preview_history_dirty_revision: u64,
    preview_history_due: f64,
    /// Navigation recorded when the current clear or restore change started.
    preview_history_base: u64,
    cleared_revision: Option<u64>,
    cleared_file_drafts_revision: Option<u64>,
    mutation_baseline: Option<(u64, u64, u64)>,
    saved_file_drafts: u64,
    attempted_file_drafts: u64,
    #[cfg(not(target_arch = "wasm32"))]
    file_drafts_dirty_revision: u64,
    #[cfg(not(target_arch = "wasm32"))]
    file_drafts_first_dirty: Option<f64>,
    #[cfg(not(target_arch = "wasm32"))]
    file_drafts_due: f64,
    #[cfg(not(target_arch = "wasm32"))]
    file_draft_retry_requested: bool,
    due: f64,
}
impl Persistence {
    pub fn new() -> Self {
        Self {
            loading: false,
            restore_enabled: true,
            restore_read_error: false,
            mutating: false,
            read_error: false,
            write_error: false,
            unbacked: false,
            file_draft_error: false,
            file_draft_read_error: false,
            partial: false,
            draft_blobs_failed: false,
            store: None,
            #[cfg(not(any(target_arch = "wasm32", mobile)))]
            profile_policy: None,
            #[cfg(not(any(target_arch = "wasm32", mobile)))]
            resetting_profile: None,
            #[cfg(not(any(target_arch = "wasm32", mobile)))]
            unapplied_policy: None,
            #[cfg(not(any(target_arch = "wasm32", mobile)))]
            reactivated: false,
            #[cfg(not(any(target_arch = "wasm32", mobile)))]
            cleared_transcripts: None,
            #[cfg(not(any(target_arch = "wasm32", mobile)))]
            cleared_preview_history: false,
            #[cfg(not(target_arch = "wasm32"))]
            layout_dir: None,
            #[cfg(not(target_arch = "wasm32"))]
            panel_widths_pending: None,
            #[cfg(not(target_arch = "wasm32"))]
            saving_panel_widths: None,
            loaded: None,
            loaded_preview_history: None,
            retrying_file_drafts: None,
            saving: None,
            saving_preview_history: None,
            #[cfg(not(target_arch = "wasm32"))]
            saving_file_drafts: None,
            saved: 0,
            saved_preview_history: 0,
            attempted_preview_history: 0,
            preview_history_dirty_revision: 0,
            preview_history_due: 0.0,
            preview_history_base: 0,
            cleared_revision: None,
            cleared_file_drafts_revision: None,
            mutation_baseline: None,
            saved_file_drafts: 0,
            attempted_file_drafts: 0,
            #[cfg(not(target_arch = "wasm32"))]
            file_drafts_dirty_revision: 0,
            #[cfg(not(target_arch = "wasm32"))]
            file_drafts_first_dirty: None,
            #[cfg(not(target_arch = "wasm32"))]
            file_drafts_due: 0.0,
            #[cfg(not(target_arch = "wasm32"))]
            file_draft_retry_requested: false,
            due: 0.0,
        }
    }
}

mod exit;
mod file_drafts;
mod load;
mod mutations;
mod preview_history;
mod snapshot;

pub(crate) use exit::finish;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use exit::release_window_store;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
