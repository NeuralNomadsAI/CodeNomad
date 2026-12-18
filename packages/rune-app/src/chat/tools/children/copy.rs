mod actions;
mod fetch;

use super::*;

fn clipboard_epoch<T>(read: impl FnOnce(&AtomicU64) -> T) -> T {
    #[cfg(not(test))]
    {
        static EPOCH: AtomicU64 = AtomicU64::new(0);
        read(&EPOCH)
    }
    #[cfg(test)]
    {
        // Each harness thread drives its own in-memory clipboard.
        std::thread_local! { static EPOCH: AtomicU64 = const { AtomicU64::new(0) }; }
        EPOCH.with(read)
    }
}

pub(crate) fn note_clipboard_write() {
    next_clipboard_epoch();
}

fn next_clipboard_epoch() -> u64 {
    clipboard_epoch(|epoch| epoch.fetch_add(1, Ordering::SeqCst).wrapping_add(1))
}

fn current_clipboard_epoch() -> u64 {
    clipboard_epoch(|epoch| epoch.load(Ordering::SeqCst))
}

enum CopySource {
    Child(CopyRevocation),
    Prompt {
        fence: Box<codenomad_client::backend::HistoryFence>,
        session: String,
        directory: Option<String>,
    },
}

pub(super) struct CopyGuard {
    epoch: u64,
    scope: Rc<()>,
    lease: Option<Weak<()>>,
    source: CopySource,
}

impl CopyGuard {
    fn revoked(&self) -> bool {
        current_clipboard_epoch() != self.epoch
            || self.lease.as_ref().is_some_and(|w| w.strong_count() == 0)
            || match &self.source {
                CopySource::Child(child) => child.is_revoked(),
                CopySource::Prompt { fence, .. } => !fence.is_current(),
            }
    }

    fn current(&self, s: &State, key: &CopyKey) -> bool {
        if !s.current_scope(&self.scope) || self.revoked() {
            return false;
        }
        let CopySource::Prompt {
            fence,
            session,
            directory,
        } = &self.source
        else {
            return true;
        };
        let CopyKey::Prompt { id, digest } = key else {
            return false;
        };
        let owner = &s.transcript_display.messages;
        owner.backend().is_some_and(|backend| {
            fence.matches_backend_connection(backend)
                && backend.session == *session
                && backend.session_directory == *directory
        }) && owner.visible(&s.messages).iter().any(|row| {
            row.id == *id && row.role == "user" && row.truncated_user_digest() == Some(*digest)
        })
    }
}

impl Children {
    pub(crate) fn cancel_copy(&mut self) {
        note_clipboard_write();
        self.report_copy = ReportCopy::Idle;
    }

    pub(in crate::chat::tools) fn commit_ready_copy(
        s: &mut State,
        key: &CopyKey,
        tx: &mut rune::Tx,
    ) -> bool {
        let ready = match &s.transcript_display.children.report_copy {
            ReportCopy::Ready {
                key: current,
                guard,
                ..
            } if current == key => {
                if !guard.current(s, key) {
                    s.transcript_display.children.report_copy = ReportCopy::Idle;
                    return false;
                }
                match std::mem::take(&mut s.transcript_display.children.report_copy) {
                    ReportCopy::Ready { text, .. } => Some(text),
                    _ => None,
                }
            }
            _ => None,
        };
        let Some(text) = ready else {
            return false;
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            note_clipboard_write();
            tx.copy(text);
            s.transcript_display.children.report_copy = ReportCopy::Copied { key: key.clone() };
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = tx;
            let epoch = next_clipboard_epoch();
            let (out, rx) = bounded(1);
            let wake = s.wake.clone();
            crate::platform::diagnostics::copy(&text, move |copied| {
                if out.try_send(copied).is_ok() {
                    wake();
                }
            });
            s.transcript_display.children.report_copy = ReportCopy::Confirming {
                key: key.clone(),
                epoch,
                rx,
            };
        }
        true
    }

    pub(in crate::chat::tools) fn copy_failed(&self, key: &CopyKey) -> bool {
        matches!(&self.report_copy, ReportCopy::Failed { key: current } if current == key)
    }

    pub(in crate::chat::tools) fn copy_copied(&self, key: &CopyKey) -> bool {
        matches!(&self.report_copy, ReportCopy::Copied { key: current } if current == key)
    }

    pub(in crate::chat::tools) fn copy_ready(&self, key: &CopyKey) -> bool {
        matches!(
            &self.report_copy,
            ReportCopy::Ready {
                key: current,
                guard,
                ..
            } if current == key && !guard.revoked()
        )
    }

    fn card_lease(&self, ui_key: &str) -> Option<Weak<()>> {
        let card = ui_key.strip_prefix("copy-").and_then(|rest| {
            rest.strip_suffix("-output")
                .or_else(|| rest.strip_suffix("-input"))
                .or_else(|| rest.strip_suffix("-error"))
                .or_else(|| rest.strip_suffix("-steps"))
        })?;
        self.entries
            .values()
            .find_map(|entry| {
                entry.cards.get(card).cloned().or_else(|| {
                    entry
                        .cards
                        .iter()
                        .find_map(|(k, w)| card.starts_with(&format!("{k}-")).then(|| w.clone()))
                })
            })
            .or_else(|| {
                self.waiting
                    .iter()
                    .find(|(_, wkey, _)| wkey == card)
                    .map(|(_, _, lease)| lease.clone())
            })
    }

    fn begin_copy(
        s: &mut State,
        tx: &mut rune::Tx,
        key: CopyKey,
        source: CopySource,
        lease: Option<Weak<()>>,
        cancel: codenomad_client::Sender<()>,
        rx: Receiver<Option<String>>,
    ) {
        let guard = CopyGuard {
            epoch: next_clipboard_epoch(),
            scope: s.input_scope.clone(),
            lease,
            source,
        };
        let baseline = Rc::new(Cell::new(None));
        #[cfg(not(target_arch = "wasm32"))]
        {
            let capture = baseline.clone();
            tx.read_clipboard(move |_: &mut State, content, _| {
                capture.set(Some(rune_theme_codenomad::clipboard::fingerprint(content)));
            });
        }
        #[cfg(target_arch = "wasm32")]
        let _ = tx;
        s.transcript_display.children.report_copy = ReportCopy::Loading {
            key,
            guard,
            baseline,
            _cancel: cancel,
            rx,
        };
    }

    pub(super) fn poll_copy(s: &mut State, tx: &mut rune::Tx) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            let confirm_outcome = match &s.transcript_display.children.report_copy {
                ReportCopy::Confirming { epoch, rx, .. } => {
                    if current_clipboard_epoch() != *epoch {
                        s.transcript_display.children.report_copy = ReportCopy::Idle;
                        return false;
                    }
                    match rx.try_recv() {
                        Ok(copied) => Some(copied),
                        Err(error) if error.is_closed() => Some(false),
                        Err(_) => return false,
                    }
                }
                _ => None,
            };
            if let Some(copied) = confirm_outcome {
                if let ReportCopy::Confirming { key, epoch, .. } =
                    std::mem::take(&mut s.transcript_display.children.report_copy)
                {
                    if current_clipboard_epoch() != epoch {
                        return false;
                    }
                    if copied {
                        note_clipboard_write();
                        s.transcript_display.children.report_copy = ReportCopy::Copied { key };
                    } else {
                        crate::shell::notifications::emit_outcome(
                            s,
                            crate::shell::notifications::Category::Sessions,
                            None,
                            crate::strings::t("messageSection.quote.copyFailed"),
                            true,
                        );
                        s.transcript_display.children.report_copy = ReportCopy::Failed { key };
                    }
                    return true;
                }
                return false;
            }
        }
        let outcome = match &s.transcript_display.children.report_copy {
            ReportCopy::Loading { key, guard, rx, .. } => {
                if !guard.current(s, key) {
                    s.transcript_display.children.report_copy = ReportCopy::Idle;
                    return false;
                }
                match rx.try_recv() {
                    Ok(body) => body,
                    Err(error) if error.is_closed() => None,
                    Err(_) => return false,
                }
            }
            _ => return false,
        };
        let ReportCopy::Loading {
            key,
            guard,
            baseline,
            ..
        } = std::mem::take(&mut s.transcript_display.children.report_copy)
        else {
            return false;
        };
        match outcome {
            Some(text) => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    tx.read_clipboard(move |s: &mut State, current, tx| {
                        if !guard.current(s, &key)
                            || baseline.get()
                                != Some(rune_theme_codenomad::clipboard::fingerprint(current))
                        {
                            return;
                        }
                        note_clipboard_write();
                        tx.copy(text);
                        s.transcript_display.children.report_copy = ReportCopy::Copied { key };
                    });
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let _ = (tx, baseline);
                    // On the web, never write to the clipboard asynchronously after an HTTP
                    // round trip: stage the payload so the user's next click writes it directly.
                    if matches!(key, CopyKey::Prompt { .. }) {
                        crate::shell::notifications::emit(
                            s,
                            crate::shell::notifications::Category::Copy,
                            Some(crate::strings::t("messageItem.actions.copy").to_owned()),
                            crate::strings::t("rune.ready"),
                        );
                    }
                    s.transcript_display.children.report_copy =
                        ReportCopy::Ready { key, text, guard };
                }
                true
            }
            _ => {
                if matches!(key, CopyKey::ToolSection(_) | CopyKey::Prompt { .. }) {
                    crate::shell::notifications::emit_outcome(
                        s,
                        crate::shell::notifications::Category::Sessions,
                        None,
                        crate::strings::t("messageSection.quote.copyFailed"),
                        true,
                    );
                }
                s.transcript_display.children.report_copy = ReportCopy::Failed { key };
                true
            }
        }
    }
}
