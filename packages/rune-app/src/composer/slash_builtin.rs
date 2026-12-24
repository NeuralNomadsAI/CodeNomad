//! Client-handled native slash commands (`/btw`, `/compact`, `/undo`, `/redo`).
use crate::{Phase, State, platform, strings::t};
use codenomad_client::{Receiver, Sender, TryRecvError, bounded, prompt_catalogue::Named};
use rune::Tx;
use rune_theme_codenomad::{catalogue, layout};
use std::rc::{Rc, Weak};

pub(crate) const BUILTIN_NAMES: &[&str] = &["btw", "compact", "undo", "redo"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BuiltinKind {
    Compact,
    Undo,
    Redo,
}

impl BuiltinKind {
    pub(crate) fn parse(text: &str) -> Option<(Self, &str)> {
        let (name, args) = super::picker::command_parts(text)?;
        if !args.is_empty() {
            return None;
        }
        let kind = match name {
            "compact" => Self::Compact,
            "undo" => Self::Undo,
            "redo" => Self::Redo,
            _ => return None,
        };
        Some((kind, args))
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Undo => "undo",
            Self::Redo => "redo",
        }
    }
}

pub(crate) fn is_builtin_name(name: &str) -> bool {
    BUILTIN_NAMES.contains(&name)
}

pub(crate) fn catalogue_items() -> [super::picker::Item; 4] {
    [
        super::picker::Item::Command(Named {
            id: "builtin:btw".into(),
            name: "btw".into(),
            description: t("promptInput.btw.commandDescription").to_owned(),
            primary: false,
            model: None,
        }),
        super::picker::Item::Command(Named {
            id: "builtin:compact".into(),
            name: "compact".into(),
            description: t("commands.compactSession.description").to_owned(),
            primary: false,
            model: None,
        }),
        super::picker::Item::Command(Named {
            id: "builtin:undo".into(),
            name: "undo".into(),
            description: t("commands.undoLastMessage.description").to_owned(),
            primary: false,
            model: None,
        }),
        super::picker::Item::Command(Named {
            id: "builtin:redo".into(),
            name: "redo".into(),
            description: t("commands.redoLastMessage.description").to_owned(),
            primary: false,
            model: None,
        }),
    ]
}

enum SlashResult {
    Compacted,
    Undone {
        restored_text: Option<String>,
    },
    Redone,
    Failed {
        kind: BuiltinKind,
        detail: Option<String>,
    },
}

struct PendingSlash {
    scope: Weak<()>,
    session: (String, String),
    cancel: Sender<()>,
    replies: Receiver<SlashResult>,
}

#[derive(Default)]
pub(crate) struct BuiltinSlash {
    pending: Option<PendingSlash>,
    bound: Option<(String, String)>,
    pub(crate) notice: Option<String>,
}

impl BuiltinSlash {
    pub(crate) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn cancel(&mut self) {
        if let Some(job) = self.pending.take() {
            job.cancel.close();
        }
    }

    pub(crate) fn reset(&mut self) {
        self.cancel();
        self.notice = None;
    }
}

fn active_session(s: &State) -> Option<(String, String)> {
    if s.screen.is_launcher() || s.no_session_composer_active() {
        return None;
    }
    let backend = s.composer.picker.backend()?;
    if backend.workspace.is_empty() || backend.session.is_empty() {
        return None;
    }
    Some((backend.workspace.clone(), backend.session.clone()))
}

pub(crate) fn can_run(s: &State, kind: BuiltinKind) -> bool {
    // Compacting is OpenCode's own work: an unreadable history here does not prevent it.
    let unreadable = s.reader.as_ref().is_some_and(|reader| reader.unreadable());
    active_session(s).is_some()
        && (crate::chat::message_actions::has_authoritative_history(s)
            || kind == BuiltinKind::Compact && unreadable)
        && s.reader.as_ref().is_none_or(|reader| !reader.blocks_send())
        && s.phase == Phase::Ready
        && !s.stream_offline
        && !s.history_detached
        && !s.composer.pending()
        && !s.composer.builtin_slash.pending()
        && !s.transcript_display.messages.pending()
        && !s.status_permissions.settling()
        && !crate::git::placement_unconfirmed(s)
        && s.composer.unconfirmed_id().is_none()
        && !super::has_unconfirmed(s)
}

fn format_error(kind: BuiltinKind, detail: Option<&str>) -> String {
    match kind {
        BuiltinKind::Compact => {
            let fallback = t("commands.compactSession.errorFallback");
            let message = detail.filter(|d| !d.trim().is_empty()).unwrap_or(fallback);
            catalogue::format(
                crate::strings::locale(),
                "commands.compactSession.alert.message",
                &[("message", message)],
            )
        }
        BuiltinKind::Undo => t("commands.undoLastMessage.failed.message").to_owned(),
        BuiltinKind::Redo => t("commands.redoLastMessage.failed.message").to_owned(),
    }
}

fn set_error(s: &mut State, tx: &mut Tx, kind: BuiltinKind, detail: Option<&str>) {
    let msg = format_error(kind, detail);
    layout::announce_alert(tx, &msg);
    s.composer.builtin_slash.bound = active_session(s);
    s.composer.builtin_slash.notice = Some(msg);
}

pub(crate) fn execute(s: &mut State, kind: BuiltinKind, tx: &mut Tx) -> bool {
    if !can_run(s, kind) {
        set_error(s, tx, kind, None);
        return false;
    }
    let Some(session) = active_session(s) else {
        set_error(s, tx, kind, None);
        return false;
    };
    let Some(backend) = s.composer.picker.backend().cloned() else {
        set_error(s, tx, kind, None);
        return false;
    };
    if kind == BuiltinKind::Undo
        && !s
            .messages
            .iter()
            .any(|row| row.role == "user" && !row.id.is_empty())
    {
        set_error(s, tx, kind, None);
        return false;
    }
    let (cancel, cancelled) = bounded(1);
    let undo = (kind == BuiltinKind::Undo).then(|| {
        crate::chat::message_actions::undo_last(s, &backend, (cancel.clone(), cancelled.clone()))
    });
    if kind == BuiltinKind::Redo {
        s.transcript_display
            .messages
            .track_revert_read(cancel.clone());
    }
    let fence = backend.history_fence();

    s.composer.builtin_slash.notice = None;
    s.composer.builtin_slash.bound = Some(session.clone());
    let (done, replies) = bounded(1);
    s.composer.builtin_slash.pending = Some(PendingSlash {
        scope: Rc::downgrade(&s.input_scope),
        session,
        cancel,
        replies,
    });
    let wake = s.wake.clone();
    platform::spawn(async move {
        let outcome = match kind {
            BuiltinKind::Undo => {
                let Some(undo) = undo else { return };
                match undo.await {
                    Ok(Some((_, text))) => SlashResult::Undone {
                        restored_text: (!text.is_empty()).then_some(text),
                    },
                    _ => SlashResult::Failed { kind, detail: None },
                }
            }
            BuiltinKind::Compact if cancelled.is_closed() || !fence.is_current() => {
                SlashResult::Failed { kind, detail: None }
            }
            BuiltinKind::Compact => match backend.compact_session().await {
                Ok(()) => SlashResult::Compacted,
                Err(err) => SlashResult::Failed {
                    kind,
                    detail: Some(err.to_string()),
                },
            },
            BuiltinKind::Redo => {
                match crate::chat::message_actions::read_revert(&backend, &fence, &cancelled).await
                {
                    Ok(Some(_)) => match backend.clear_message_revert().await {
                        Ok(()) => SlashResult::Redone,
                        Err(_) => SlashResult::Failed { kind, detail: None },
                    },
                    Ok(None) | Err(_) => SlashResult::Failed { kind, detail: None },
                }
            }
        };
        let _ = done.send(outcome).await;
        wake();
    });
    true
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    let current = active_session(s);
    if (s.composer.builtin_slash.bound.is_some() || s.composer.builtin_slash.notice.is_some())
        && s.composer.builtin_slash.bound != current
    {
        s.composer.builtin_slash.bound = current.clone();
        s.composer.builtin_slash.reset();
        changed = true;
    }

    if let Some(pending) = &s.composer.builtin_slash.pending {
        let reply = pending.replies.try_recv();
        if let Ok(result) = reply {
            let valid = pending.scope.ptr_eq(&Rc::downgrade(&s.input_scope))
                && current.as_ref() == Some(&pending.session);
            s.composer.builtin_slash.pending = None;
            if valid {
                match result {
                    SlashResult::Compacted => {
                        s.composer.builtin_slash.notice = None;
                        crate::chat::reader::invalidate(s);
                    }
                    SlashResult::Redone => {
                        s.composer.builtin_slash.notice = None;
                        crate::chat::reader::invalidate(s);
                        super::clear_undo_prefill(s);
                    }
                    SlashResult::Undone { restored_text } => {
                        s.composer.builtin_slash.notice = None;
                        crate::chat::reader::invalidate(s);
                        if let Some(text) = restored_text
                            && s.draft.text.is_empty()
                            && s.composer.draft.attachments.is_empty()
                            && !s.composer.attachments_missing
                            && !super::recall::is_active(s)
                            && !s.composer.device.busy()
                            && !s.composer_editing_locked()
                        {
                            s.composer.exit_shell_mode();
                            s.draft.replace_text(&text);
                            s.composer.draft_was_empty.set(s.draft.text.is_empty());
                            super::record_undo_prefill(s);
                            s.composer.mark_edited();
                            s.composer.picker.changed(
                                &s.draft,
                                &s.composer.draft,
                                &s.reads,
                                &s.wake,
                            );
                            tx.focus("composer", false);
                            super::capture_workspace(s);
                        }
                    }
                    SlashResult::Failed { kind, detail } => {
                        set_error(s, tx, kind, detail.as_deref());
                    }
                }
            }
            changed = true;
        } else if let Err(TryRecvError::Closed) = reply {
            s.composer.builtin_slash.pending = None;
            changed = true;
        }
    }

    changed
}
