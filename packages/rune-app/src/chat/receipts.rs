use crate::{
    State,
    backend::Backend,
    screen,
    strings::{locale, t},
};
use codenomad_client::{
    Receiver, Sender, bounded,
    interruption_receipts::{Decision, Origin, Receipt, ReceiptPage},
};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, TextRole, catalogue,
    layout::{self, Layout},
};
use std::{
    collections::{HashMap, HashSet},
    rc::{Rc, Weak},
};

#[cfg(test)]
mod tests;
mod view;
pub(super) use view::{for_message, session};

#[derive(Default)]
pub(crate) struct Receipts {
    backend: Option<Backend>,
    entries: HashMap<Option<String>, Entry>,
    pub(crate) input_frame: Option<f64>,
}

#[derive(Default)]
struct Entry {
    receipt: Vec<Receipt>,
    next: Option<String>,
    visible: Option<Weak<()>>,
    on_screen: bool,
    holds_place: bool,
    deferred_at: Option<f64>,
    suspended: bool,
    job: Option<Job>,
    dirty: bool,
    failed: bool,
    retry_more: bool,
}

struct Job {
    _cancel: Sender<()>,
    result: Receiver<Option<ReceiptPage>>,
    more: bool,
}

impl Entry {
    fn has_banner(&self) -> bool {
        !self.receipt.is_empty() || self.next.is_some() || self.failed
    }
}

impl Receipts {
    #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
    pub(crate) fn session_count(&self) -> usize {
        self.entries
            .get(&None)
            .map_or(0, |entry| entry.receipt.len())
    }

    pub(crate) fn bind(&mut self, backend: Backend) {
        self.clear();
        self.backend = backend.session.starts_with("ses").then_some(backend);
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }

    pub(super) fn suspend(&mut self) {
        for (message, entry) in &mut self.entries {
            entry.on_screen = message.is_none();
            entry.suspended = message.is_some();
            entry.dirty |= entry.job.take().is_some();
        }
    }

    pub(crate) fn invalidate(&mut self, message: Option<String>) {
        if let Some(entry) = self.entries.get_mut(&message) {
            entry.dirty = true;
        }
    }

    pub(crate) fn reconnect(&mut self) {
        for entry in self.entries.values_mut() {
            entry.dirty = true;
        }
    }

    pub(super) fn awaiting_first_page(&self, message: &str) -> bool {
        self.backend.is_some()
            && self
                .entries
                .get(&Some(message.into()))
                .is_none_or(|entry| entry.dirty || entry.job.is_some())
    }

    pub(super) fn lease(s: &State, message: &str) -> Rc<()> {
        s.transcript_display
            .receipts
            .entries
            .get(&Some(message.into()))
            .and_then(|entry| entry.visible.as_ref())
            .and_then(Weak::upgrade)
            .unwrap_or_default()
    }

    fn active(s: &State) -> bool {
        !s.screen.is_launcher()
            && !crate::git::has_preview(s)
            && !crate::files::has_preview(s)
            && !crate::chat::mission_has_reader(s)
            && matches!(s.phase, crate::Phase::Ready | crate::Phase::Streaming)
    }

    pub(super) fn demand(
        s: &mut State,
        message: &str,
        visible: bool,
        holds_place: bool,
        lease: &Rc<()>,
    ) -> bool {
        let active = Self::active(s);
        let key = Some(message.to_owned());
        let receipts = &mut s.transcript_display.receipts;
        if let Some(entry) = receipts.entries.get_mut(&key) {
            entry.on_screen = visible;
            entry.holds_place = holds_place;
            entry.visible = Some(Rc::downgrade(lease));
            entry.suspended = false;
            if !visible {
                entry.dirty |= entry.job.take().is_some();
            }
            active && receipts.backend.is_some() && visible && entry.dirty && entry.job.is_none()
        } else if visible && receipts.backend.is_some() {
            if receipts.entries.len() >= 24 {
                // A reserved row needs its first reply to release the extra height.
                let victim = receipts
                    .entries
                    .iter()
                    .filter(|(key, e)| {
                        key.is_some() && (holds_place || !e.on_screen && e.suspended)
                    })
                    .min_by_key(|(_, e)| (e.on_screen, e.has_banner(), e.job.is_some()))
                    .map(|(key, _)| key.clone());
                let Some(victim) = victim else { return false };
                receipts.entries.remove(&victim);
            }
            receipts.entries.entry(key).or_insert_with(|| Entry {
                visible: Some(Rc::downgrade(lease)),
                on_screen: true,
                holds_place,
                dirty: true,
                ..Entry::default()
            });
            active
        } else {
            false
        }
    }

    fn start(
        &mut self,
        key: &Option<String>,
        more: bool,
        reads: &crate::platform::reads::Reads,
        wake: &rune::Waker,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(entry) = self
            .entries
            .get_mut(key)
            .filter(|entry| entry.job.is_none())
        else {
            return;
        };
        let cursor = if more {
            if entry.dirty {
                return;
            }
            let Some(next) = entry.next.clone() else {
                return;
            };
            Some(next)
        } else {
            None
        };
        entry.dirty = false;
        entry.failed = false;
        entry.retry_more = more;
        entry.deferred_at = None;
        let (cancel, cancelled) = bounded(1);
        let (out, result) = bounded(1);
        entry.job = Some(Job {
            _cancel: cancel,
            result,
            more,
        });
        let (key, reads, wake) = (key.clone(), reads.clone(), wake.clone());
        crate::platform::spawn(async move {
            let Some(_slot) = reads.background(&cancelled).await else {
                return;
            };
            let Some(result) = crate::platform::reads::cancellable(
                &cancelled,
                backend.permission_receipts(key.as_deref(), cursor.as_deref()),
            )
            .await
            else {
                return;
            };
            let page = result.ok().filter(|page| {
                page.next
                    .as_ref()
                    .is_none_or(|next| Some(next) != cursor.as_ref())
            });
            if out.send(page).await.is_ok() {
                wake();
            }
        });
    }

    pub(crate) fn poll(s: &mut State, visible: bool) -> bool {
        let active = visible && Self::active(s);
        let receipts = &mut s.transcript_display.receipts;
        let input_frame = receipts.input_frame.take();
        if !visible {
            receipts.suspend();
            return false;
        }
        if !active || receipts.backend.is_none() {
            for entry in receipts.entries.values_mut() {
                entry.dirty |= entry.job.take().is_some();
            }
            return false;
        }
        receipts.entries.entry(None).or_insert_with(|| Entry {
            on_screen: true,
            dirty: true,
            ..Entry::default()
        });
        receipts.entries.retain(|_, entry| {
            entry.suspended
                || entry
                    .visible
                    .as_ref()
                    .is_none_or(|lease| lease.strong_count() != 0)
        });
        let mut changed = false;
        let mut preserve_place = false;
        let mut load = Vec::new();
        for (key, entry) in &mut receipts.entries {
            if entry.holds_place
                && let Some(frame) = input_frame
                && let Some(job) = &entry.job
            {
                if job.result.is_empty() {
                    continue;
                }
                // Poll runs before input and again after the handlers in the same frame.
                if *entry.deferred_at.get_or_insert(frame) == frame {
                    (s.wake)();
                    continue;
                }
            }
            if let Some((more, result)) = entry
                .job
                .as_ref()
                .and_then(|job| job.result.try_recv().ok().map(|result| (job.more, result)))
            {
                entry.job = None;
                if !entry.dirty {
                    let had_banner = entry.has_banner();
                    if let Some(page) = result {
                        if !more {
                            entry.receipt.clear();
                        }
                        let mut seen: HashSet<_> = entry
                            .receipt
                            .iter()
                            .map(|row| row.request_id.clone())
                            .collect();
                        entry.receipt.extend(
                            page.receipts
                                .into_iter()
                                .filter(|row| seen.insert(row.request_id.clone())),
                        );
                        entry.next = page.next;
                    } else {
                        entry.failed = true;
                    }
                    // Releasing a tall reservation can clamp the viewport to the end.
                    preserve_place |= std::mem::take(&mut entry.holds_place)
                        || key.is_none() && (had_banner || entry.has_banner());
                    changed = true;
                }
            }
            if entry.on_screen && entry.dirty && entry.job.is_none() {
                load.push(key.clone());
            }
        }
        for key in load {
            receipts.start(&key, false, &s.reads, &s.wake);
        }
        if preserve_place {
            super::reader::preserve_anchor_in_place(s);
        }
        changed
    }
}
