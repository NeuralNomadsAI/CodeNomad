use super::Persistence;
use crate::preview;
use codenomad_client::{TryRecvError, bounded};

const PREVIEW_HISTORY_DEBOUNCE_SECS: f64 = 0.5;

impl Persistence {
    pub fn take_loaded_preview_history(&mut self) -> Option<Vec<u8>> {
        self.loaded_preview_history.take()
    }

    pub fn mark_preview_history_cleared(&mut self, current_revision: u64) {
        self.saving_preview_history = None;
        self.loaded_preview_history = None;
        self.saved_preview_history = current_revision;
        self.preview_history_dirty_revision = current_revision;
        self.preview_history_due = 0.0;
    }

    pub fn poll_preview_history(
        &mut self,
        host: &preview::Host,
        now: f64,
        tx: &mut rune::Tx,
        wake: rune::Waker,
    ) {
        if let Some(rx) = &self.saving_preview_history {
            match rx.try_recv() {
                Ok((saved, Ok(true))) => {
                    self.saved_preview_history = self.saved_preview_history.max(saved);
                    self.saving_preview_history = None;
                }
                Ok(_) | Err(TryRecvError::Closed) => {
                    self.saving_preview_history = None;
                }
                Err(TryRecvError::Empty) => return,
            }
        }
        if self.store.is_none()
            || self.loading
            || !self.restore_enabled
            || self.mutating
            || self.read_error
        {
            return;
        }
        let revision = host.history_revision();
        if revision <= self.saved_preview_history {
            return;
        }
        if revision != self.preview_history_dirty_revision {
            self.preview_history_dirty_revision = revision;
            self.preview_history_due = now + PREVIEW_HISTORY_DEBOUNCE_SECS;
        }
        if now < self.preview_history_due {
            tx.wake_at(self.preview_history_due);
            return;
        }
        let Some(store) = self.store.clone() else {
            return;
        };
        let entries = preview::persistence::snapshot_entries(host);
        let (out, input) = bounded(1);
        self.saving_preview_history = Some(input);
        let write =
            store.start_save_preview_history_with(move || preview::persistence::encode(&entries));
        crate::platform::spawn(async move {
            let _ = out.send((revision, write.await)).await;
            wake();
        });
    }

    pub fn flush_preview_history(&mut self, host: &preview::Host) {
        if self.mutating || self.read_error || self.loading || !self.restore_enabled {
            return;
        }
        let revision = host.history_revision();
        if revision <= self.saved_preview_history {
            return;
        }
        let Some(store) = &self.store else {
            return;
        };
        let entries = preview::persistence::snapshot_entries(host);
        let bytes = preview::persistence::encode(&entries);
        self.saving_preview_history = None;
        if store.save_preview_history_exit(bytes).is_ok() {
            self.saved_preview_history = revision;
            self.preview_history_dirty_revision = revision;
        }
    }
}
