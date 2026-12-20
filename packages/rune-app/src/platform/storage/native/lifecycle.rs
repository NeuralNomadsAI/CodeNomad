use super::{
    ClearOutcome, FileDraftQueue, Files, ProfileControl, RestoreMode, Result, Store, WriteGate,
    files::reconcile_restore_marker, sync_directory,
};
#[cfg(not(mobile))]
use super::{TAURI_IMPORT_BLOCKED, WINDOW_FILES, windows};
use std::path::{Path, PathBuf};

impl Store {
    pub async fn open(directory: PathBuf) -> Result<Self> {
        Self::open_inner(directory, None, false, true).await
    }

    #[cfg(not(mobile))]
    pub(crate) async fn open_window(
        directory: PathBuf,
        profile: PathBuf,
        leads_profile: bool,
        primary: bool,
    ) -> Result<Self> {
        Self::open_inner(directory, Some(profile), leads_profile, primary).await
    }

    pub(crate) fn manages_startup_state(&self) -> bool {
        if self.manages_profile {
            return true;
        }
        #[cfg(not(mobile))]
        if let Some(profile) = &self.files.restore_profile
            && let Ok(mut control) = self.profile_control.lock()
        {
            if control.files.is_some() {
                return true;
            }
            let now = std::time::Instant::now();
            if control.next_attempt.is_none_or(|next| now >= next) {
                control.next_attempt = Some(now + std::time::Duration::from_millis(500));
                if matches!(windows::main_is_open(profile), Ok(false)) {
                    control.files = Files::open(profile.clone()).ok().map(std::sync::Arc::new);
                }
            }
            return control.files.is_some();
        }
        false
    }

    fn profile_controls(&self) -> Option<std::sync::Arc<Files>> {
        self.profile_control.lock().ok()?.files.clone()
    }

    #[cfg(not(mobile))]
    pub(crate) fn refresh_profile_control(&self) {
        if self.files.restore_profile.is_some()
            && let Ok(mut control) = self.profile_control.lock()
        {
            control.next_attempt = None;
        }
    }

    async fn open_inner(
        directory: PathBuf,
        restore_profile: Option<PathBuf>,
        leads_profile: bool,
        primary: bool,
    ) -> Result<Self> {
        let (files, restore, profile_control, manages_profile) =
            tokio::task::spawn_blocking(move || {
                if !primary && restore_profile.is_some() {
                    Files::prepare_directory(
                        directory.parent().ok_or("missing window state directory")?,
                    )?;
                }
                let mut files = Files::open(directory)?;
                let separate_profile = restore_profile
                    .as_ref()
                    .filter(|profile| *profile != &files.directory);
                #[cfg(mobile)]
                let profile_control = {
                    let _ = leads_profile;
                    None
                };
                #[cfg(not(mobile))]
                let profile_control = separate_profile
                    .filter(|_| primary || leads_profile)
                    .and_then(|profile| Files::open(profile.clone()).ok());
                let manages_profile = separate_profile.is_none() || profile_control.is_some();
                files.keep_window = restore_profile.as_ref().map(|profile| {
                    if primary {
                        profile.clone()
                    } else {
                        files.directory.clone()
                    }
                });
                #[cfg(not(mobile))]
                {
                    files.primary_window = primary;
                    files.restore_profile = restore_profile;
                }
                #[cfg(not(mobile))]
                if let Some(profile) = &files.restore_profile {
                    let saved = files.load_file("window-policy.json", 128)?;
                    let (generation, keep) = windows::window_generation(
                        profile,
                        &files.directory,
                        primary,
                        saved.as_deref(),
                    )?;
                    if !keep {
                        for name in WINDOW_FILES {
                            files.remove_file(name)?;
                        }
                        files.clear_blobs()?;
                    }
                    files.accept_generation(generation)?;
                }
                // Only an absent marker defaults to enabled; unreadable/malformed files stay Unknown
                // so writes stay blocked without being mistaken for an explicit Disable.
                let restore = match profile_control.as_ref().unwrap_or(&files).restore_enabled() {
                    Ok(true) => RestoreMode::Enabled,
                    Ok(false) => RestoreMode::Disabled,
                    Err(_) => RestoreMode::Unknown,
                };
                if restore == RestoreMode::Disabled {
                    let _ = files.clear_blobs();
                }
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>((
                    files,
                    restore,
                    profile_control,
                    manages_profile,
                ))
            })
            .await??;
        let store = Self {
            files: std::sync::Arc::new(files),
            profile_control: std::sync::Arc::new(std::sync::Mutex::new(ProfileControl {
                files: profile_control.map(std::sync::Arc::new),
                ..Default::default()
            })),
            manages_profile,
            state_lock: Default::default(),
            file_drafts_lock: Default::default(),
            #[cfg(not(mobile))]
            preferences_frame_lock: Default::default(),
            staged: Default::default(),
            staged_seq: Default::default(),
            file_drafts_queue: Default::default(),
            mission_seen_write: Default::default(),
            gate: std::sync::Arc::new(std::sync::Mutex::new(WriteGate::new(restore))),
        };
        Ok(store)
    }

    pub async fn restore_enabled(&self) -> Result<bool> {
        let files = self
            .profile_controls()
            .unwrap_or_else(|| self.files.clone());
        let state_lock = self.state_lock.clone();
        let gate = self.gate.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = state_lock.lock().map_err(|_| "state store unavailable")?;
            let result = files.restore_enabled();
            if let Ok(mut gate) = gate.lock() {
                gate.restore = match &result {
                    Ok(true) => RestoreMode::Enabled,
                    Ok(false) => RestoreMode::Disabled,
                    Err(_) => RestoreMode::Unknown,
                };
            }
            result
        })
        .await?
    }

    pub fn begin_startup_mutation(&self) {
        if let Ok(mut gate) = self.gate.lock() {
            gate.frozen = true;
            gate.generation = gate.generation.wrapping_add(1);
        }
        if let Ok(mut staged) = self.staged.lock() {
            *staged = None;
        }
        self.staged_seq
            .fetch_add(1, std::sync::atomic::Ordering::Release);
        self.cancel_file_drafts_save();
    }

    pub(super) fn remove_startup_files(
        files: &Files,
        profile_control: Option<&Files>,
        state_lock: &std::sync::Mutex<()>,
        file_drafts_lock: &std::sync::Mutex<()>,
        staged: &std::sync::Mutex<Option<Vec<u8>>>,
        queue: &std::sync::Mutex<FileDraftQueue>,
        clear_registry: bool,
    ) -> ClearOutcome {
        let (state_ok, outlines_ok, preview_history_ok, transcripts_ok) = match state_lock.lock() {
            Ok(_guard) => {
                if let Ok(mut staged) = staged.lock() {
                    *staged = None;
                }
                // An explicit clear must not resurrect the old Tauri snapshot on the next launch.
                #[cfg(not(mobile))]
                let blocked = files.save_file(TAURI_IMPORT_BLOCKED, 0, b"").is_ok()
                    && profile_control.is_none_or(|profile| {
                        profile.save_file(TAURI_IMPORT_BLOCKED, 0, b"").is_ok()
                    });
                #[cfg(mobile)]
                let blocked = true;
                let state_ok = blocked
                    && files.remove_file("state.json").is_ok()
                    && files.clear_blobs().is_ok();
                let state_ok = profile_control.is_none_or(|profile| {
                    profile.remove_file("state.json").is_ok() && profile.clear_blobs().is_ok()
                }) && state_ok;
                #[cfg(not(mobile))]
                let state_ok = if clear_registry {
                    windows::clear(
                        &profile_control.unwrap_or(files).directory,
                        files.keep_window.as_deref(),
                    )
                    .and_then(|()| {
                        if let Some(profile) = &files.restore_profile {
                            let policy = windows::policy(profile)?;
                            files.accept_generation(policy.generation)?;
                        }
                        Ok(())
                    })
                    .is_ok()
                } else {
                    true
                } && state_ok;
                #[cfg(mobile)]
                let _ = clear_registry;
                let outlines_ok = files.remove_file("outlines-v1.json").is_ok();
                let outlines_ok = profile_control
                    .is_none_or(|profile| profile.remove_file("outlines-v1.json").is_ok())
                    && outlines_ok;
                let preview_history_ok = files.remove_file(super::PREVIEW_HISTORY_FILE).is_ok();
                let preview_history_ok = profile_control
                    .is_none_or(|profile| profile.remove_file(super::PREVIEW_HISTORY_FILE).is_ok())
                    && preview_history_ok;
                let transcripts_ok = files.remove_file(super::TRANSCRIPTS_CACHE_FILE).is_ok();
                let transcripts_ok = profile_control.is_none_or(|profile| {
                    profile.remove_file(super::TRANSCRIPTS_CACHE_FILE).is_ok()
                }) && transcripts_ok;
                (state_ok, outlines_ok, preview_history_ok, transcripts_ok)
            }
            Err(_) => (false, false, false, false),
        };
        // Release state_lock before waiting for file_drafts_lock so startup-state
        // reads and writes are never blocked behind a slow file-draft sync.
        if let Ok(mut state) = queue.lock() {
            state.cancel_all();
        }
        let drafts_ok = match file_drafts_lock.lock() {
            Ok(_drafts) => {
                files.remove_file("workspace-file-drafts.json").is_ok()
                    && profile_control.is_none_or(|profile| {
                        profile.remove_file("workspace-file-drafts.json").is_ok()
                    })
            }
            Err(_) => false,
        };
        ClearOutcome {
            state_ok,
            outlines_ok,
            drafts_ok,
            preview_history_ok,
            transcripts_ok,
        }
    }

    pub async fn set_restore_enabled(&self, enabled: bool) -> Result<bool> {
        if !self.manages_startup_state() {
            return Err("window does not own the startup preference".into());
        }
        self.set_restore_enabled_with_sync(enabled, sync_directory)
            .await
    }

    pub(super) async fn set_restore_enabled_with_sync(
        &self,
        enabled: bool,
        sync_dir: impl FnOnce(&Path) -> std::io::Result<()> + Send + 'static,
    ) -> Result<bool> {
        let files = self.files.clone();
        let profile_control = self.profile_controls();
        let state_lock = self.state_lock.clone();
        let file_drafts_lock = self.file_drafts_lock.clone();
        let staged = self.staged.clone();
        let queue = self.file_drafts_queue.clone();
        let gate = self.gate.clone();
        tokio::task::spawn_blocking(move || {
            let settings = profile_control.as_deref().unwrap_or(&files);
            let previous = if let Ok(mut gate) = gate.lock() {
                gate.frozen = true;
                gate.generation = gate.generation.wrapping_add(1);
                gate.restore
            } else {
                return Err("state store unavailable".into());
            };
            if let Ok(mut state) = queue.lock() {
                state.cancel_all();
            }
            let expected = if enabled {
                RestoreMode::Enabled
            } else {
                RestoreMode::Disabled
            };
            if enabled {
                // Only purge leftover files when transitioning from a confirmed Disabled state;
                // an unreadable/malformed preference must not erase user files on enable.
                if previous == RestoreMode::Disabled {
                    let cleaned = Self::remove_startup_files(
                        &files,
                        profile_control.as_deref(),
                        &state_lock,
                        &file_drafts_lock,
                        &staged,
                        &queue,
                        true,
                    );
                    if !cleaned.all_ok() {
                        if let Ok(mut gate) = gate.lock() {
                            gate.frozen = false;
                        }
                        return Err("startup state cleanup failed".into());
                    }
                }
                let saved = match state_lock.lock() {
                    Ok(_guard) => {
                        let stage = settings.save_restore_enabled_with_sync(true, sync_dir);
                        let actual = match settings.restore_enabled() {
                            Ok(true) => RestoreMode::Enabled,
                            Ok(false) => RestoreMode::Disabled,
                            Err(_) => RestoreMode::Unknown,
                        };
                        if let Ok(mut gate) = gate.lock() {
                            gate.restore = actual;
                            gate.generation = gate.generation.wrapping_add(1);
                            gate.frozen = false;
                        }
                        reconcile_restore_marker(stage, actual, expected)
                    }
                    Err(_) => {
                        if let Ok(mut gate) = gate.lock() {
                            gate.frozen = false;
                        }
                        Err("state store unavailable".into())
                    }
                };
                saved?;
                return Ok(true);
            }
            let saved = match state_lock.lock() {
                Ok(_guard) => {
                    let stage = settings.save_restore_enabled_with_sync(false, sync_dir);
                    let actual = match settings.restore_enabled() {
                        Ok(true) => RestoreMode::Enabled,
                        Ok(false) => RestoreMode::Disabled,
                        Err(_) => RestoreMode::Unknown,
                    };
                    if let Ok(mut gate) = gate.lock() {
                        gate.restore = actual;
                        gate.generation = gate.generation.wrapping_add(1);
                    }
                    reconcile_restore_marker(stage, actual, expected)
                }
                Err(_) => Err("state store unavailable".into()),
            };
            if let Err(err) = saved {
                if let Ok(mut gate) = gate.lock() {
                    gate.frozen = false;
                }
                return Err(err);
            }
            let cleaned = Self::remove_startup_files(
                &files,
                profile_control.as_deref(),
                &state_lock,
                &file_drafts_lock,
                &staged,
                &queue,
                true,
            );
            if let Ok(mut gate) = gate.lock() {
                gate.frozen = false;
            }
            Ok(cleaned.all_ok())
        })
        .await?
    }

    pub async fn clear_startup_state(&self) -> Result<ClearOutcome> {
        if !self.manages_startup_state() {
            return Err("window does not own the startup preference".into());
        }
        let files = self.files.clone();
        let profile_control = self.profile_controls();
        let state_lock = self.state_lock.clone();
        let file_drafts_lock = self.file_drafts_lock.clone();
        let staged = self.staged.clone();
        let queue = self.file_drafts_queue.clone();
        let gate = self.gate.clone();
        tokio::task::spawn_blocking(move || {
            if let Ok(mut gate) = gate.lock() {
                gate.frozen = true;
                gate.generation = gate.generation.wrapping_add(1);
            }
            if let Ok(mut state) = queue.lock() {
                state.cancel_all();
            }
            let outcome = Self::remove_startup_files(
                &files,
                profile_control.as_deref(),
                &state_lock,
                &file_drafts_lock,
                &staged,
                &queue,
                true,
            );
            if let Ok(mut gate) = gate.lock() {
                gate.frozen = false;
            }
            Ok(outcome)
        })
        .await?
    }
}
