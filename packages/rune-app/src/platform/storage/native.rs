#[cfg(any(mobile, test))]
mod android_unconfirmed;
mod auxiliary;
mod draft_blobs;
mod file_drafts;
mod files;
mod lifecycle;
#[cfg(not(mobile))]
mod profile_policy;
mod snapshots;
#[cfg(not(mobile))]
pub(crate) mod windows;

use super::*;
use crate::mission_seen::PendingSeen;
#[cfg(mobile)]
pub(crate) use android_unconfirmed::android_startup_generation;
#[cfg(test)]
pub(crate) use android_unconfirmed::reset_android_unconfirmed_dir_for_test;
#[cfg(any(mobile, test))]
pub(crate) use android_unconfirmed::{
    acknowledge_startup_unconfirmed_warning, begin_android_startup_check,
    clear_unconfirmed_preference_writes, peek_unconfirmed_preference_writes_async,
    persist_unconfirmed_preference_writes,
};
pub(crate) use draft_blobs::{DraftSnapshot, payloads as draft_payloads};
use file_drafts::FileDraftQueue;
pub use files::Files;
use files::{plain, sync_directory};
use std::fs;

#[cfg(not(mobile))]
const TAURI_IMPORT_BLOCKED: &str = "tauri-import-blocked";
#[cfg(not(mobile))]
const WINDOW_FILES: [&str; 5] = [
    "state.json",
    "outlines-v1.json",
    "workspace-file-drafts.json",
    PREVIEW_HISTORY_FILE,
    TRANSCRIPTS_CACHE_FILE,
];

pub(super) struct WriteGate {
    pub(super) generation: u64,
    pub(super) restore: RestoreMode,
    pub(super) frozen: bool,
}

impl WriteGate {
    fn new(restore: RestoreMode) -> Self {
        Self {
            generation: 0,
            restore,
            frozen: false,
        }
    }

    pub(super) fn admit(&self) -> Option<u64> {
        (!self.frozen && self.restore == RestoreMode::Enabled).then_some(self.generation)
    }

    pub(super) fn allows(&self, generation: u64) -> bool {
        !self.frozen && self.restore == RestoreMode::Enabled && self.generation == generation
    }
}

#[derive(Default)]
struct ProfileControl {
    files: Option<std::sync::Arc<Files>>,
    #[cfg(not(mobile))]
    next_attempt: Option<std::time::Instant>,
}

#[derive(Clone)]
pub struct Store {
    files: std::sync::Arc<Files>,
    profile_control: std::sync::Arc<std::sync::Mutex<ProfileControl>>,
    manages_profile: bool,
    state_lock: std::sync::Arc<std::sync::Mutex<()>>,
    file_drafts_lock: std::sync::Arc<std::sync::Mutex<()>>,
    #[cfg(not(mobile))]
    preferences_frame_lock: std::sync::Arc<std::sync::Mutex<()>>,
    staged: std::sync::Arc<std::sync::Mutex<Option<Vec<u8>>>>,
    staged_seq: std::sync::Arc<std::sync::atomic::AtomicU64>,
    file_drafts_queue: std::sync::Arc<std::sync::Mutex<FileDraftQueue>>,
    mission_seen_write:
        std::sync::Arc<std::sync::Mutex<Option<tokio::task::JoinHandle<PendingSeen>>>>,
    pub(super) gate: std::sync::Arc<std::sync::Mutex<WriteGate>>,
}

#[cfg(test)]
mod tests;
