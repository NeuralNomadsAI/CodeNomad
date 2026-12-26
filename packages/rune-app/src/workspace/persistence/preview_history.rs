use super::{DecodedPreviewHistory, Persistence};
use crate::preview;
use codenomad_client::{TryRecvError, bounded};

const PREVIEW_HISTORY_DEBOUNCE_SECS: f64 = 0.5;

impl Persistence {
    pub fn take_loaded_preview_history(&mut self) -> Option<DecodedPreviewHistory> {
        self.loaded_preview_history.take()
    }

    /// Navigation recorded while the clear was running stays unsaved.
    pub fn mark_preview_history_cleared(&mut self) {
        self.saving_preview_history = None;
        self.loaded_preview_history = None;
        self.saved_preview_history = self.preview_history_base;
        self.attempted_preview_history = self.preview_history_base;
        self.preview_history_dirty_revision = self.preview_history_base;
        self.preview_history_due = 0.0;
    }

    pub fn poll_preview_history(
        &mut self,
        host: &preview::Host,
        now: f64,
        tx: &mut rune::Tx,
        wake: rune::Waker,
    ) {
        if let Some((in_flight, rx)) = &self.saving_preview_history {
            match rx.try_recv() {
                Ok((saved, Ok(true))) => {
                    self.saved_preview_history = self.saved_preview_history.max(saved);
                    self.attempted_preview_history = self.attempted_preview_history.max(saved);
                    self.saving_preview_history = None;
                }
                // Suppress tight retry loops on write failure or skipped gate until a newer
                // navigation revision arrives or an explicit retry is requested.
                Ok(_) | Err(TryRecvError::Closed) => {
                    self.attempted_preview_history = self.attempted_preview_history.max(*in_flight);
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
        if revision <= self.saved_preview_history || revision <= self.attempted_preview_history {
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
        self.saving_preview_history = Some((revision, input));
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
        if let Some((in_flight, rx)) = self.saving_preview_history.take() {
            match rx.try_recv() {
                Ok((saved, Ok(true))) => {
                    self.saved_preview_history = self.saved_preview_history.max(saved);
                    self.attempted_preview_history = self.attempted_preview_history.max(saved);
                }
                Ok(_) | Err(TryRecvError::Closed) => {}
                Err(TryRecvError::Empty) => {
                    #[cfg(not(target_arch = "wasm32"))]
                    if in_flight == revision
                        && let Ok(Ok((saved, Ok(true)))) = crate::platform::block_on(async {
                            tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv()).await
                        })
                    {
                        self.saved_preview_history = self.saved_preview_history.max(saved);
                        self.attempted_preview_history = self.attempted_preview_history.max(saved);
                    }
                    #[cfg(target_arch = "wasm32")]
                    let _ = in_flight;
                }
            }
        }
        if revision <= self.saved_preview_history {
            return;
        }
        let Some(store) = &self.store else {
            return;
        };
        let entries = preview::persistence::snapshot_entries(host);
        let bytes = preview::persistence::encode(&entries);
        if store.save_preview_history_exit(bytes).is_ok() {
            self.saved_preview_history = revision;
            self.attempted_preview_history = revision;
            self.preview_history_dirty_revision = revision;
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::{platform::storage::Store, preview::SessionPreview};
    use rune::{Env, Runtime};

    #[test]
    fn failed_preview_history_write_suppresses_retry_until_new_revision_or_explicit_retry() {
        let parent = std::env::temp_dir().join(codenomad_client::http::client_id().unwrap());
        std::fs::create_dir(&parent).unwrap();
        let root = parent.join("rune");
        let store = crate::platform::block_on(Store::open(root)).unwrap();
        let mut persistence = Persistence::new();
        persistence.store = Some(store);

        let mut host = preview::Host::new(crate::workspace::preview_hooks());
        host.sessions.insert(
            preview::PreviewKey::new("direct", "ses_1"),
            SessionPreview::new("http://localhost:3000/".into(), false),
        );
        host.mark_history_dirty_if_nonempty();
        assert_eq!(host.history_revision(), 1);

        let (tx_done, rx_done) = bounded(1);
        crate::platform::block_on(async {
            let _ = tx_done.send((1, Err("disk full".into()))).await;
        });
        persistence.saving_preview_history = Some((1, rx_done));
        persistence.preview_history_dirty_revision = 1;
        persistence.preview_history_due = 0.0;

        let wake: rune::Waker = std::sync::Arc::new(|| {});
        let mut rt = Runtime::new((), |_, _| rune::el(), (100.0, 100.0), Env::new(true, 1.0));
        rt.update(|_, tx| {
            persistence.poll_preview_history(&host, 10.0, tx, wake.clone());
            persistence.poll_preview_history(&host, 20.0, tx, wake.clone());
        });
        assert!(persistence.saving_preview_history.is_none());
        assert_eq!(persistence.saved_preview_history, 0);
        assert_eq!(persistence.attempted_preview_history, 1);

        // Explicit retry re-arms the same revision immediately when due has elapsed.
        persistence.retry();
        assert_eq!(persistence.attempted_preview_history, 0);
        rt.update(|_, tx| {
            persistence.poll_preview_history(&host, 20.0, tx, wake.clone());
        });
        let (_, rx_retry) = persistence
            .saving_preview_history
            .take()
            .expect("explicit retry must start a save");
        let _ = crate::platform::block_on(rx_retry.recv());

        // A skipped write is also suppressed until a newer navigation revision arrives.
        let (tx_skip, rx_skip) = bounded(1);
        crate::platform::block_on(async {
            let _ = tx_skip.send((1, Ok(false))).await;
        });
        persistence.saving_preview_history = Some((1, rx_skip));
        rt.update(|_, tx| {
            persistence.poll_preview_history(&host, 21.0, tx, wake.clone());
        });
        assert!(persistence.saving_preview_history.is_none());
        assert_eq!(persistence.attempted_preview_history, 1);

        host.mark_history_dirty_if_nonempty();
        assert_eq!(host.history_revision(), 2);
        rt.update(|_, tx| {
            persistence.poll_preview_history(&host, 21.0, tx, wake.clone());
        });
        assert!(persistence.saving_preview_history.is_none());
        rt.update(|_, tx| {
            persistence.poll_preview_history(&host, 22.0, tx, wake.clone());
        });
        let (_, rx_next) = persistence
            .saving_preview_history
            .take()
            .expect("newer revision must save after debounce");
        let _ = crate::platform::block_on(rx_next.recv());

        persistence.store = None;
        let _ = std::fs::remove_dir_all(parent);
    }
}
