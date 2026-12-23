#[cfg(target_arch = "wasm32")]
use super::super::decode;
use super::super::{Snapshot, panel_layout};
use super::Persistence;
use crate::{
    files::document::store::Store as Documents, history::Result, platform::storage::Store,
};
#[cfg(not(target_arch = "wasm32"))]
use codenomad_client::TryRecvError;
use codenomad_client::bounded;
use std::path::PathBuf;

async fn load_snapshot(store: &Store) -> Result<Option<Snapshot>> {
    #[cfg(not(target_arch = "wasm32"))]
    return store.load_draft_snapshot::<Snapshot>().await;
    #[cfg(target_arch = "wasm32")]
    store.load().await.and_then(|bytes| {
        bytes
            .map(|bytes| decode(&bytes).map_err(|_| "invalid saved workspace".into()))
            .transpose()
    })
}

impl Persistence {
    pub fn start(&mut self, directory: Option<PathBuf>, documents: &Documents, wake: rune::Waker) {
        if self.store.is_none() {
            // An unopened store may already contain drafts, even if its lock cannot be acquired.
            documents.block_file_draft_updates(true);
        }
        if self.loading || self.store.is_some() || self.read_error {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        let Some(directory) = directory else {
            return;
        };
        #[cfg(not(any(target_arch = "wasm32", mobile)))]
        let window_storage = crate::platform::window_restore::window_storage(&directory);
        #[cfg(not(any(target_arch = "wasm32", mobile)))]
        let layout_dir = window_storage
            .as_ref()
            .map_or_else(|| directory.clone(), |(path, _, _, _)| path.clone());
        #[cfg(mobile)]
        let layout_dir = directory.clone();
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.layout_dir = Some(layout_dir.clone());
        }
        self.unbacked = false;
        self.write_error = false;
        #[cfg(target_arch = "wasm32")]
        let _ = directory;
        let (out, input) = bounded(1);
        self.loaded = Some(input);
        self.loading = true;
        crate::platform::spawn(async move {
            let result = async {
                #[cfg(not(any(target_arch = "wasm32", mobile)))]
                let store = match window_storage {
                    Some((path, profile, leader, primary)) => {
                        Store::open_window(path, profile, leader, primary).await?
                    }
                    None => Store::open(directory).await?,
                };
                #[cfg(mobile)]
                let store = Store::open(directory).await?;
                #[cfg(target_arch = "wasm32")]
                let store = Store::open().await?;
                let restore_enabled = store.restore_enabled().await.ok();
                let (snapshot, drafts, preview_history) = match restore_enabled {
                    Some(true) => {
                        #[cfg(not(target_arch = "wasm32"))]
                        {
                            let drafts_store = store.clone();
                            let drafts_task =
                                tokio::task::spawn(
                                    async move { drafts_store.load_file_drafts().await },
                                );
                            #[cfg(all(not(test), not(mobile)))]
                            let snapshot = {
                                let sources = crate::host::tauri_client_state_sources(&layout_dir);
                                match super::load_desktop_snapshot(&store, &layout_dir, sources)
                                    .await
                                {
                                    Ok(Some(bytes)) => store
                                        .hydrate_draft_snapshot::<Snapshot>(bytes)
                                        .await
                                        .map(Some),
                                    Ok(None) => Ok(None),
                                    Err(err) => Err(err),
                                }
                            };
                            #[cfg(any(test, mobile))]
                            let snapshot = load_snapshot(&store).await;
                            let preview_history = store
                                .load_preview_history_with(crate::preview::persistence::decode)
                                .await
                                .ok()
                                .flatten()
                                .unwrap_or_default();
                            let drafts = match drafts_task.await {
                                Ok(result) => result,
                                Err(err) => Err(err.into()),
                            };
                            (snapshot, drafts, preview_history)
                        }
                        #[cfg(target_arch = "wasm32")]
                        {
                            let snapshot = load_snapshot(&store).await;
                            let drafts = store.load_file_drafts().await;
                            let preview_history = store
                                .load_preview_history_with(crate::preview::persistence::decode)
                                .await
                                .ok()
                                .flatten()
                                .unwrap_or_default();
                            (snapshot, drafts, preview_history)
                        }
                    }
                    Some(false) => (Ok(None), Ok(None), Vec::new()),
                    None => (
                        Err("invalid restore preference".into()),
                        Err("invalid restore preference".into()),
                        Vec::new(),
                    ),
                };
                #[cfg(not(target_arch = "wasm32"))]
                let snapshot_widths = if restore_enabled == Some(true) {
                    snapshot
                        .as_ref()
                        .ok()
                        .and_then(Option::as_ref)
                        .map_or([None; 2], |s| s.panel_widths)
                } else {
                    [None; 2]
                };
                #[cfg(not(target_arch = "wasm32"))]
                let panel_widths =
                    panel_layout::load_native_with_fallback(&layout_dir, snapshot_widths);
                #[cfg(target_arch = "wasm32")]
                let panel_widths = [None; 2];
                Ok((
                    store,
                    restore_enabled,
                    snapshot,
                    panel_widths,
                    drafts,
                    preview_history,
                ))
            }
            .await;
            let _ = out.send(result).await;
            wake();
        });
    }

    pub fn poll_load(
        &mut self,
    ) -> Option<(Option<Snapshot>, [Option<u16>; 2], Result<Option<Vec<u8>>>)> {
        if self.mutating {
            self.loaded = None;
            self.loading = false;
            return None;
        }
        let result = self.loaded.as_ref()?.try_recv().ok()?;
        self.loaded = None;
        self.loading = false;
        match result {
            Ok((store, restore_enabled, snapshot, panel_widths, drafts, preview_history)) => {
                self.restore_read_error = restore_enabled.is_none();
                let enabled = restore_enabled.unwrap_or(false);
                self.restore_enabled = enabled;
                self.read_error = self.restore_read_error || (enabled && snapshot.is_err());
                let snapshot = if enabled {
                    snapshot.ok().flatten()
                } else {
                    None
                };
                self.loaded_preview_history = if enabled && !preview_history.is_empty() {
                    Some(preview_history)
                } else {
                    None
                };
                let merged_widths = panel_layout::merge_widths(
                    panel_widths,
                    snapshot.as_ref().map_or([None; 2], |s| s.panel_widths),
                );
                self.saved = snapshot.as_ref().map_or(0, |s| s.revision);
                self.store = Some(store);
                Some((
                    snapshot,
                    merged_widths,
                    if enabled || self.restore_read_error {
                        drafts
                    } else {
                        Ok(None)
                    },
                ))
            }
            Err(_) => {
                self.read_error = true;
                None
            }
        }
    }

    pub(super) fn reload_from_store(&mut self, store: Store, wake: rune::Waker) {
        if self.loading {
            return;
        }
        self.loading = true;
        // Resume a policy that could not apply: it may still have open content to rearm.
        #[cfg(not(any(target_arch = "wasm32", mobile)))]
        if self.profile_policy.is_none() {
            self.profile_policy = self
                .unapplied_policy
                .as_ref()
                .map(|unapplied| unapplied.policy.clone());
        }
        let (out, input) = bounded(1);
        self.loaded = Some(input);
        // A healthy file sidecar may already have local edits or deletions.
        let reload_drafts = self.restore_read_error || self.file_draft_read_error;
        #[cfg(not(target_arch = "wasm32"))]
        let layout_dir = self.layout_dir.clone();
        crate::platform::spawn(async move {
            let result = async {
                let restore_enabled = store.restore_enabled().await.ok();
                let (snapshot, drafts, preview_history) = match restore_enabled {
                    Some(true) => {
                        #[cfg(not(target_arch = "wasm32"))]
                        {
                            let drafts_task = reload_drafts.then(|| {
                                let drafts_store = store.clone();
                                tokio::task::spawn(
                                    async move { drafts_store.load_file_drafts().await },
                                )
                            });
                            let snapshot = load_snapshot(&store).await;
                            let preview_history = store
                                .load_preview_history_with(crate::preview::persistence::decode)
                                .await
                                .ok()
                                .flatten()
                                .unwrap_or_default();
                            let drafts = match drafts_task {
                                Some(task) => match task.await {
                                    Ok(result) => result,
                                    Err(err) => Err(err.into()),
                                },
                                None => Ok(None),
                            };
                            (snapshot, drafts, preview_history)
                        }
                        #[cfg(target_arch = "wasm32")]
                        {
                            let snapshot = load_snapshot(&store).await;
                            let drafts = if reload_drafts {
                                store.load_file_drafts().await
                            } else {
                                Ok(None)
                            };
                            let preview_history = store
                                .load_preview_history_with(crate::preview::persistence::decode)
                                .await
                                .ok()
                                .flatten()
                                .unwrap_or_default();
                            (snapshot, drafts, preview_history)
                        }
                    }
                    Some(false) => (Ok(None), Ok(None), Vec::new()),
                    None => (
                        Err("invalid restore preference".into()),
                        Err("invalid restore preference".into()),
                        Vec::new(),
                    ),
                };
                #[cfg(not(target_arch = "wasm32"))]
                let snapshot_widths = if restore_enabled == Some(true) {
                    snapshot
                        .as_ref()
                        .ok()
                        .and_then(Option::as_ref)
                        .map_or([None; 2], |s| s.panel_widths)
                } else {
                    [None; 2]
                };
                #[cfg(not(target_arch = "wasm32"))]
                let panel_widths = layout_dir
                    .as_deref()
                    .map(|dir| panel_layout::load_native_with_fallback(dir, snapshot_widths))
                    .unwrap_or(snapshot_widths);
                #[cfg(target_arch = "wasm32")]
                let panel_widths = [None; 2];
                Ok((
                    store,
                    restore_enabled,
                    snapshot,
                    panel_widths,
                    drafts,
                    preview_history,
                ))
            }
            .await;
            let _ = out.send(result).await;
            wake();
        });
    }

    pub fn save_panel_widths(&mut self, widths: [Option<u16>; 2], wake: rune::Waker) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.layout_dir.is_none() || widths.iter().all(Option::is_none) {
                return;
            }
            self.panel_widths_pending = Some(widths);
            self.poll_panel_widths(wake);
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (widths, wake);
        }
    }

    pub fn poll_panel_widths(&mut self, wake: rune::Waker) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(rx) = &self.saving_panel_widths {
                match rx.try_recv() {
                    Ok(written) => {
                        self.saving_panel_widths = None;
                        if self.panel_widths_pending == Some(written) {
                            self.panel_widths_pending = None;
                        }
                    }
                    Err(TryRecvError::Empty) => return,
                    Err(TryRecvError::Closed) => {
                        self.saving_panel_widths = None;
                    }
                }
            }
            let (Some(dir), Some(widths)) = (self.layout_dir.clone(), self.panel_widths_pending)
            else {
                return;
            };
            let ticket = panel_layout::claim_save_ticket(&dir);
            let (out, input) = bounded(1);
            self.saving_panel_widths = Some(input);
            crate::platform::spawn(async move {
                panel_layout::save_native_with_ticket(&dir, widths, ticket);
                let _ = out.send(widths).await;
                wake();
            });
        }
        #[cfg(target_arch = "wasm32")]
        let _ = wake;
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn flush_panel_widths(&mut self, widths: [Option<u16>; 2]) {
        let target = self
            .panel_widths_pending
            .take()
            .or_else(|| widths.iter().any(Option::is_some).then_some(widths));
        if let (Some(dir), Some(widths)) = (&self.layout_dir, target) {
            panel_layout::save_native(dir, widths);
        }
    }
}
