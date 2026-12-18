use super::Persistence;
use crate::files::document::store::Store as Documents;
#[cfg(not(target_arch = "wasm32"))]
use codenomad_client::TryRecvError;
use codenomad_client::{Receiver, bounded};

#[cfg(not(target_arch = "wasm32"))]
const FILE_DRAFT_DEBOUNCE_SECS: f64 = 0.25;
#[cfg(not(target_arch = "wasm32"))]
const FILE_DRAFT_MAX_WAIT_SECS: f64 = 2.0;

impl Persistence {
    pub fn retry_file_drafts(&mut self, wake: rune::Waker) {
        if self.mutating {
            return;
        }
        let Some(store) = self.store.clone() else {
            return;
        };
        if self.read_error || self.restore_read_error {
            // Keep the store lock and block writes until poll_load accepts the new read.
            self.reload_from_store(store, wake);
            return;
        }
        if !self.file_draft_read_error || self.retrying_file_drafts.is_some() {
            return;
        }
        let (out, input) = bounded(1);
        self.retrying_file_drafts = Some(input);
        crate::platform::spawn(async move {
            let _ = out.send(store.load_file_drafts().await).await;
            wake();
        });
    }

    pub fn poll_file_draft_retry(&mut self, documents: &Documents) -> bool {
        if !self.restore_enabled || self.mutating {
            self.retrying_file_drafts = None;
            return false;
        }
        let Some(Ok(result)) = self.retrying_file_drafts.as_ref().map(Receiver::try_recv) else {
            return false;
        };
        self.retrying_file_drafts = None;
        self.file_draft_read_error = match result {
            Ok(Some(bytes)) => !documents.hydrate_file_drafts(&bytes),
            Ok(None) => false,
            Err(_) => true,
        };
        documents.block_file_draft_updates(self.file_draft_read_error);
        self.attempted_file_drafts = self.saved_file_drafts;
        #[cfg(not(target_arch = "wasm32"))]
        if !self.file_draft_read_error {
            self.file_drafts_dirty_revision = documents.file_draft_revision();
            self.file_drafts_first_dirty = None;
            self.file_drafts_due = 0.0;
            self.file_draft_retry_requested = true;
        }
        true
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn drain_file_draft_save(&mut self) {
        let Some((_, rx)) = &self.saving_file_drafts else {
            return;
        };
        match rx.try_recv() {
            Ok((revision, ok)) => {
                self.saving_file_drafts = None;
                self.file_draft_error = !ok;
                if ok {
                    self.saved_file_drafts = self.saved_file_drafts.max(revision);
                    self.file_draft_retry_requested = false;
                }
            }
            Err(TryRecvError::Closed) => {
                self.saving_file_drafts = None;
                self.file_draft_error = true;
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    pub fn flush_file_drafts(&mut self, documents: &Documents) -> bool {
        if self.mutating || self.restore_read_error {
            return false;
        }
        if !self.restore_enabled {
            return true;
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.save_file_drafts_since(documents, self.saved_file_drafts)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.drain_file_draft_save();
            self.file_draft_retry_requested = false;
            self.file_drafts_first_dirty = None;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            if let Some((in_flight_revision, rx)) = self.saving_file_drafts.take() {
                if !self.file_draft_read_error
                    && in_flight_revision == documents.file_draft_revision()
                {
                    if let Some(remaining) =
                        deadline.checked_duration_since(std::time::Instant::now())
                    {
                        match crate::platform::block_on(async {
                            tokio::time::timeout(remaining, rx.recv()).await
                        }) {
                            Ok(Ok((revision, true))) => {
                                self.saved_file_drafts = self.saved_file_drafts.max(revision);
                                self.file_draft_error = false;
                            }
                            Ok(Ok((_, false))) | Ok(Err(_)) => {
                                self.file_draft_error = true;
                            }
                            Err(_) => {
                                if let Some(store) = &self.store {
                                    store.cancel_file_drafts_save();
                                }
                                self.file_draft_error = true;
                            }
                        }
                    }
                }
            }
            loop {
                let Some((revision, bytes)) = documents.file_draft_snapshot(self.saved_file_drafts)
                else {
                    return !self.file_draft_error;
                };
                self.attempted_file_drafts = revision;
                let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now())
                else {
                    self.file_draft_error = true;
                    return false;
                };
                if self.file_draft_read_error
                    || self.store.as_ref().is_none_or(|store| {
                        store
                            .save_file_drafts_exit_within(bytes, remaining)
                            .is_err()
                    })
                {
                    self.file_draft_error = true;
                    return false;
                }
                self.saved_file_drafts = revision;
                self.cleared_file_drafts_revision = None;
                self.file_draft_error = false;
            }
        }
    }

    pub fn poll_file_drafts(
        &mut self,
        documents: &Documents,
        now: f64,
        tx: &mut rune::Tx,
        wake: rune::Waker,
    ) {
        if !self.restore_enabled || self.mutating {
            #[cfg(not(target_arch = "wasm32"))]
            self.drain_file_draft_save();
            return;
        }
        let current_rev = documents.file_draft_revision();
        if let Some(cleared) = self.cleared_file_drafts_revision {
            if current_rev == cleared {
                #[cfg(not(target_arch = "wasm32"))]
                self.drain_file_draft_save();
                return;
            }
            self.cleared_file_drafts_revision = None;
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (now, tx, wake);
            self.save_file_drafts_since(documents, self.attempted_file_drafts);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.drain_file_draft_save();
            let current = documents.file_draft_revision();
            if current <= self.saved_file_drafts {
                self.file_drafts_first_dirty = None;
                self.file_draft_retry_requested = false;
            } else if current != self.file_drafts_dirty_revision {
                let first = *self.file_drafts_first_dirty.get_or_insert(now);
                self.file_drafts_dirty_revision = current;
                if !self.file_draft_retry_requested {
                    self.file_drafts_due =
                        (now + FILE_DRAFT_DEBOUNCE_SECS).min(first + FILE_DRAFT_MAX_WAIT_SECS);
                }
            }
            let Some(store) = self.store.clone() else {
                if self.unbacked && current > self.saved_file_drafts {
                    self.file_draft_error = true;
                }
                return;
            };
            if self.file_draft_read_error
                || (self.file_draft_error && !self.file_draft_retry_requested)
                || self.saving_file_drafts.is_some()
                || self.attempted_file_drafts >= current
                || self.saved_file_drafts >= current
            {
                return;
            }
            if now < self.file_drafts_due {
                tx.wake_at(self.file_drafts_due);
                return;
            }
            let Some((revision, bytes)) = documents.file_draft_snapshot(self.saved_file_drafts)
            else {
                return;
            };
            self.file_draft_retry_requested = false;
            self.file_drafts_first_dirty = None;
            self.attempted_file_drafts = revision;
            let (out, input) = bounded(1);
            self.saving_file_drafts = Some((revision, input));
            let write = store.start_file_drafts_save(bytes);
            crate::platform::spawn(async move {
                let ok = matches!(write.await, Ok(true));
                let _ = out.send((revision, ok)).await;
                wake();
            });
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn save_file_drafts_since(&mut self, documents: &Documents, revision: u64) -> bool {
        let Some((revision, bytes)) = documents.file_draft_snapshot(revision) else {
            return !self.file_draft_error;
        };
        self.attempted_file_drafts = revision;
        if self.file_draft_read_error {
            self.file_draft_error = true;
            return false;
        }
        let Some(store) = self.store.as_ref() else {
            self.file_draft_error = true;
            return false;
        };
        if store.save_file_drafts(&bytes).is_err() {
            // Keep unsaved draft bytes staged so pagehide retries writing them and withholds
            // record release if sessionStorage quota still rejects the write.
            store.stage_pending_file_drafts(Some(bytes));
            self.file_draft_error = true;
            return false;
        }
        self.saved_file_drafts = revision;
        self.cleared_file_drafts_revision = None;
        self.file_draft_error = false;
        true
    }
}
