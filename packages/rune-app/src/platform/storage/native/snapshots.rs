#[cfg(any(not(mobile), test))]
use super::MAX_BYTES;
#[cfg(not(mobile))]
use super::TAURI_IMPORT_BLOCKED;
use super::{
    Files, OUTLINE_BYTES, PREVIEW_HISTORY_BYTES, PREVIEW_HISTORY_FILE, Result, Store, draft_blobs,
};
#[cfg(not(mobile))]
use std::fs;

impl Store {
    #[cfg(any(not(mobile), test))]
    pub async fn load(&self) -> Result<Option<Vec<u8>>> {
        let files = self.files.clone();
        let state_lock = self.state_lock.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = state_lock.lock().map_err(|_| "state store unavailable")?;
            files.load()
        })
        .await?
    }

    pub async fn load_draft_snapshot<S: draft_blobs::DraftSnapshot>(&self) -> Result<Option<S>> {
        let files = self.files.clone();
        let state_lock = self.state_lock.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = state_lock.lock().map_err(|_| "state store unavailable")?;
            files.load_snapshot()
        })
        .await?
    }

    #[cfg(all(not(test), not(mobile)))]
    pub(crate) async fn hydrate_draft_snapshot<S: draft_blobs::DraftSnapshot>(
        &self,
        bytes: Vec<u8>,
    ) -> Result<S> {
        let files = self.files.clone();
        let state_lock = self.state_lock.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = state_lock.lock().map_err(|_| "state store unavailable")?;
            files.load_snapshot_from_bytes(&bytes)
        })
        .await?
    }

    #[cfg(not(mobile))]
    pub(crate) async fn load_or_import(
        &self,
        import: impl FnOnce() -> Option<Vec<u8>> + Send + 'static,
    ) -> Result<(Option<Vec<u8>>, bool)> {
        let files = self.files.clone();
        let state_lock = self.state_lock.clone();
        let gate = self.gate.clone();
        let generation = gate.lock().ok().and_then(|gate| gate.admit());
        tokio::task::spawn_blocking(move || {
            let _guard = state_lock.lock().map_err(|_| "state store unavailable")?;
            if let Some(bytes) = files.load()? {
                return Ok((Some(bytes), false));
            }
            let Some(generation) = generation else {
                return Ok((None, false));
            };
            if !matches!(
                fs::symlink_metadata(files.directory.join(TAURI_IMPORT_BLOCKED)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound
            ) {
                return Ok((None, false));
            }
            let Some(bytes) = import() else {
                return Ok((None, false));
            };
            let published = files.save_file_with(
                "state.json",
                MAX_BYTES,
                &bytes,
                || true,
                |temporary, destination| {
                    let gate = gate.lock().map_err(|_| "state store unavailable")?;
                    if !gate.allows(generation) {
                        return Ok(false);
                    }
                    fs::rename(temporary, destination)?;
                    Ok(true)
                },
            );
            match published {
                Ok(false) => Ok((None, false)),
                // Keep the recovered data available in this launch even if the disk write failed.
                Ok(true) | Err(_) => Ok((Some(bytes), true)),
            }
        })
        .await?
    }

    pub async fn load_outlines(&self) -> Result<Option<Vec<u8>>> {
        self.load_startup_cache("outlines-v1.json", OUTLINE_BYTES)
            .await
    }

    pub async fn load_preview_history_with<T: Send + 'static>(
        &self,
        decode: impl FnOnce(&[u8]) -> T + Send + 'static,
    ) -> Result<Option<T>> {
        let files = self.files.clone();
        let state_lock = self.state_lock.clone();
        tokio::task::spawn_blocking(move || {
            let bytes = {
                let _guard = state_lock.lock().map_err(|_| "state store unavailable")?;
                files.load_file(PREVIEW_HISTORY_FILE, PREVIEW_HISTORY_BYTES)?
            };
            Ok(bytes.as_deref().map(decode))
        })
        .await?
    }

    pub fn start_save_preview_history_with(
        &self,
        encode: impl FnOnce() -> Vec<u8> + Send + 'static,
    ) -> impl std::future::Future<Output = Result<bool>> + Send + 'static {
        self.start_save_startup_cache(PREVIEW_HISTORY_FILE, PREVIEW_HISTORY_BYTES, encode)
    }

    pub fn save_preview_history_exit(&self, bytes: Vec<u8>) -> Result<()> {
        let generation = self
            .gate
            .lock()
            .ok()
            .and_then(|g| g.admit())
            .ok_or("preview history store unavailable")?;
        let files = self.files.clone();
        let state_lock = self.state_lock.clone();
        let gate = self.gate.clone();
        let saved = crate::platform::block_on(async {
            tokio::time::timeout(
                std::time::Duration::from_secs(2),
                tokio::task::spawn_blocking(move || -> Result<bool> {
                    let current = || gate.lock().is_ok_and(|g| g.allows(generation));
                    let _guard = state_lock.lock().map_err(|_| "state store unavailable")?;
                    files.save_file_if(PREVIEW_HISTORY_FILE, PREVIEW_HISTORY_BYTES, &bytes, current)
                }),
            )
            .await??
        })?;
        saved
            .then_some(())
            .ok_or_else(|| "preview history not saved".into())
    }

    pub(crate) async fn load_startup_cache(
        &self,
        name: &'static str,
        limit: usize,
    ) -> Result<Option<Vec<u8>>> {
        let files = self.files.clone();
        let state_lock = self.state_lock.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = state_lock.lock().map_err(|_| "state store unavailable")?;
            files.load_file(name, limit)
        })
        .await?
    }

    #[cfg(test)]
    pub fn start_save_outlines(
        &self,
        bytes: Vec<u8>,
    ) -> impl std::future::Future<Output = Result<()>> + Send + 'static {
        let write = self.start_save_outlines_with(move || bytes);
        async move { write.await.map(|_| ()) }
    }

    // Returns false when the startup-state gate skips the write.
    pub fn start_save_outlines_with(
        &self,
        encode: impl FnOnce() -> Vec<u8> + Send + 'static,
    ) -> impl std::future::Future<Output = Result<bool>> + Send + 'static {
        self.start_save_startup_cache("outlines-v1.json", OUTLINE_BYTES, encode)
    }

    pub(crate) fn start_save_startup_cache(
        &self,
        name: &'static str,
        limit: usize,
        encode: impl FnOnce() -> Vec<u8> + Send + 'static,
    ) -> impl std::future::Future<Output = Result<bool>> + Send + 'static {
        // Capture generation synchronously at admission so a task polled after Clear cannot pass,
        // while keeping serialization off the UI thread.
        let generation = self.gate.lock().ok().and_then(|g| g.admit());
        let files = self.files.clone();
        let state_lock = self.state_lock.clone();
        let gate = self.gate.clone();
        async move {
            let Some(generation) = generation else {
                return Ok(false);
            };
            tokio::task::spawn_blocking(move || {
                let current = || gate.lock().is_ok_and(|g| g.allows(generation));
                if !current() {
                    return Ok(false);
                }
                let bytes = encode();
                let _guard = state_lock.lock().map_err(|_| "state store unavailable")?;
                files.save_file_if(name, limit, &bytes, current)
            })
            .await?
        }
    }

    #[cfg(test)]
    pub async fn save_outlines(&self, bytes: Vec<u8>) -> Result<()> {
        self.start_save_outlines(bytes).await
    }

    #[cfg(test)]
    pub fn start_save(
        &self,
        bytes: Vec<u8>,
    ) -> impl std::future::Future<Output = Result<bool>> + Send + 'static {
        self.start_save_with(bytes, |files, bytes, current| {
            files.save_file_if("state.json", MAX_BYTES, bytes, current)
        })
    }

    pub fn start_save_draft_snapshot<S: draft_blobs::DraftSnapshot>(
        &self,
        bytes: Vec<u8>,
        payloads: draft_blobs::Payloads,
    ) -> impl std::future::Future<Output = Result<bool>> + Send + 'static {
        self.start_save_with(bytes, move |files, bytes, current| {
            files.save_snapshot_with::<S>(bytes, &payloads, current)
        })
    }

    fn start_save_with(
        &self,
        bytes: Vec<u8>,
        write: impl FnOnce(&Files, &[u8], &dyn Fn() -> bool) -> Result<bool> + Send + 'static,
    ) -> impl std::future::Future<Output = Result<bool>> + Send + 'static {
        // A superseded snapshot must never acknowledge a persisted revision.
        let generation = self.gate.lock().ok().and_then(|g| g.admit());
        let seq = self.staged_seq.load(std::sync::atomic::Ordering::Acquire);
        let files = self.files.clone();
        let state_lock = self.state_lock.clone();
        let staged = self.staged.clone();
        let staged_seq = self.staged_seq.clone();
        let gate = self.gate.clone();
        async move {
            let generation = generation.ok_or("snapshot store unavailable")?;
            tokio::task::spawn_blocking(move || {
                let _guard = state_lock.lock().map_err(|_| "state store unavailable")?;
                let current = || {
                    gate.lock().is_ok_and(|g| g.allows(generation))
                        && staged_seq.load(std::sync::atomic::Ordering::Acquire) == seq
                        && staged
                            .lock()
                            .is_ok_and(|s| s.as_ref().is_none_or(|latest| *latest == bytes))
                };
                if !current() {
                    return Ok(false);
                }
                write(&files, &bytes, &current)
            })
            .await?
        }
    }

    #[cfg(test)]
    pub async fn save(&self, bytes: Vec<u8>) -> Result<()> {
        self.start_save(bytes).await.map(drop)
    }

    pub(crate) fn stage_seq(&self) -> u64 {
        self.staged_seq.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn stage_pending(&self) {
        self.staged_seq
            .fetch_add(1, std::sync::atomic::Ordering::Release);
        if let Ok(mut staged) = self.staged.lock() {
            *staged = None;
        }
    }

    pub fn stage(&self, bytes: &[u8], _: &[(String, String)]) {
        if let Ok(mut staged) = self.staged.lock() {
            if bytes.is_empty() {
                if staged.take().is_some() {
                    self.staged_seq
                        .fetch_add(1, std::sync::atomic::Ordering::Release);
                }
            } else if self.gate.lock().is_ok_and(|g| g.admit().is_some())
                && staged.as_deref() != Some(bytes)
            {
                *staged = Some(bytes.to_vec());
                self.staged_seq
                    .fetch_add(1, std::sync::atomic::Ordering::Release);
            }
        }
    }

    #[cfg(test)]
    pub fn save_exit(&self, bytes: Vec<u8>) -> Result<()> {
        self.save_exit_with(bytes, |files, bytes, current| {
            files.save_file_if("state.json", MAX_BYTES, bytes, current)
        })
    }

    pub fn save_draft_snapshot_exit<S: draft_blobs::DraftSnapshot>(
        &self,
        bytes: Vec<u8>,
        payloads: draft_blobs::Payloads,
    ) -> Result<()> {
        self.save_exit_with(bytes, move |files, bytes, current| {
            files.save_snapshot_with::<S>(bytes, &payloads, current)
        })
    }

    fn save_exit_with(
        &self,
        bytes: Vec<u8>,
        write: impl FnOnce(&Files, &[u8], &dyn Fn() -> bool) -> Result<bool> + Send + 'static,
    ) -> Result<()> {
        self.stage(&bytes, &[]);
        let published = crate::platform::block_on(async {
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                self.start_save_with(bytes, write),
            )
            .await?
        })?;
        published
            .then_some(())
            .ok_or_else(|| "snapshot not saved".into())
    }
}
