//! Client-handled native slash commands (`/btw`, `/compact`, `/undo`, `/redo`).
use crate::{Phase, State, platform, strings::t};
use codenomad_client::{Receiver, Sender, bounded, prompt_catalogue::Named};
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

pub(crate) fn can_run(s: &State) -> bool {
    active_session(s).is_some()
        && crate::chat::message_actions::has_authoritative_history(s)
        && s.phase == Phase::Ready
        && !s.stream_offline
        && !s.history_detached
        && !s.composer.pending()
        && !s.composer.builtin_slash.pending()
        && !s.transcript_display.messages.pending()
        && !s.status_permissions.settling()
        && !crate::git::placement_unconfirmed(s)
        && s.composer.unconfirmed_id().is_none()
        && !crate::workspace::has_unconfirmed(s)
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
    if !can_run(s) {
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
    // Every loaded message in session order, with the body of user prompts: the undo boundary
    // may be any message.
    let messages: Vec<(String, Option<String>)> = s
        .messages
        .iter()
        .filter(|row| !row.id.is_empty())
        .map(|row| {
            (
                row.id.clone(),
                (row.role == "user").then(|| row.body.clone()),
            )
        })
        .collect();
    if kind == BuiltinKind::Undo && messages.iter().all(|(_, body)| body.is_none()) {
        set_error(s, tx, kind, None);
        return false;
    }

    s.composer.builtin_slash.notice = None;
    s.composer.builtin_slash.bound = Some(session.clone());
    let (cancel, cancelled) = bounded(1);
    let (done, replies) = bounded(1);
    s.composer.builtin_slash.pending = Some(PendingSlash {
        scope: Rc::downgrade(&s.input_scope),
        session,
        cancel,
        replies,
    });
    let wake = s.wake.clone();
    platform::spawn(async move {
        let outcome = platform::reads::cancellable(&cancelled, async move {
            match kind {
                BuiltinKind::Compact => match backend.session_compact().await {
                    Ok(()) => SlashResult::Compacted,
                    Err(err) => SlashResult::Failed {
                        kind,
                        detail: Some(err.to_string()),
                    },
                },
                BuiltinKind::Undo => {
                    let boundary = match backend.staged_revert().await {
                        Ok(boundary) => boundary,
                        Err(_) => {
                            return SlashResult::Failed { kind, detail: None };
                        }
                    };
                    let end = boundary.as_deref().map_or(messages.len(), |b| {
                        codenomad_client::history::before_revert(&messages, b, |(id, _)| id)
                    });
                    let target = messages[..end]
                        .iter()
                        .rev()
                        .find_map(|(id, body)| Some((id, body.as_ref()?)));
                    let Some((message_id, body)) = target else {
                        return SlashResult::Failed { kind, detail: None };
                    };
                    match backend.stage_message_revert(message_id).await {
                        Ok(()) => SlashResult::Undone {
                            restored_text: (!body.is_empty()).then(|| body.clone()),
                        },
                        Err(_) => SlashResult::Failed { kind, detail: None },
                    }
                }
                BuiltinKind::Redo => match backend.staged_revert().await {
                    Ok(Some(_)) => match backend.clear_message_revert().await {
                        Ok(()) => SlashResult::Redone,
                        Err(_) => SlashResult::Failed { kind, detail: None },
                    },
                    Ok(None) | Err(_) => SlashResult::Failed { kind, detail: None },
                },
            }
        })
        .await;
        if let Some(result) = outcome {
            let _ = done.send(result).await;
            wake();
        }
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
        if let Ok(result) = pending.replies.try_recv() {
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
                            && s.composer.recall.is_none()
                            && !s.composer.device.busy()
                            && !s.composer_editing_locked()
                        {
                            s.composer.exit_shell_mode();
                            s.draft.replace_text(&text);
                            s.composer.draft_was_empty.set(s.draft.text.is_empty());
                            super::record_undo_prefill(s);
                            s.composer.mark_edited();
                            s.composer.picker.changed(&s.draft, &s.reads, &s.wake);
                            tx.focus("composer", false);
                            crate::workspace::capture(s);
                        }
                    }
                    SlashResult::Failed { kind, detail } => {
                        set_error(s, tx, kind, detail.as_deref());
                    }
                }
            }
            changed = true;
        } else if pending.replies.is_closed() {
            s.composer.builtin_slash.pending = None;
            changed = true;
        }
    }

    changed
}
