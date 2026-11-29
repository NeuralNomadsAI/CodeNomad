//! Ephemeral `/btw` side-question window controller (`PromptAsideWindow.tsx` + `usePromptAside.ts`).
use crate::{Phase, State, platform, screen, strings::t};
use codenomad_client::{Receiver, Sender, bounded};
use rune::{El, Key, KeyEvent, Tx, edit::TextEdit};
use rune_theme_codenomad::{
    composer::{self as theme_composer, aside as theme_aside},
    layout,
};
use std::rc::{Rc, Weak};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AsideError {
    Empty,
    Failed,
}

impl AsideError {
    fn key(self) -> &'static str {
        match self {
            Self::Empty => "promptInput.btw.empty",
            Self::Failed => "promptInput.btw.failed",
        }
    }
}

struct PendingAsk {
    scope: Weak<()>,
    session: (String, String),
    cancel: Sender<()>,
    replies: Receiver<Result<String, ()>>,
}

#[cfg(target_arch = "wasm32")]
struct PendingCopy {
    answer: String,
    replies: Receiver<bool>,
}

#[derive(Default)]
pub(crate) struct Aside {
    pub(crate) open: bool,
    pub(crate) question: TextEdit,
    pub(crate) answer: String,
    error: Option<AsideError>,
    copied: bool,
    copy_failed: bool,
    pending: Option<PendingAsk>,
    #[cfg(target_arch = "wasm32")]
    copying: Option<PendingCopy>,
    bound: Option<(String, String)>,
}

impl Aside {
    pub(crate) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn cancel(&mut self) {
        if let Some(job) = self.pending.take() {
            job.cancel.close();
        }
    }

    pub(crate) fn close_and_reset(&mut self) {
        self.cancel();
        self.open = false;
        self.question.clear();
        self.answer.clear();
        self.error = None;
        self.copied = false;
        self.copy_failed = false;
        #[cfg(target_arch = "wasm32")]
        {
            self.copying = None;
        }
    }

    #[cfg(test)]
    pub(crate) fn error_key(&self) -> Option<&'static str> {
        self.error.map(AsideError::key)
    }
}

/// Parses `/btw` or `/btw <question>` (matching Solid `/^\/btw(?:\s+([\s\S]*))?$/`), outside shell mode.
pub(crate) fn parse_btw(text: &str) -> Option<&str> {
    let trimmed = text.trim_matches(super::tokens::whitespace);
    let rest = trimmed.strip_prefix("/btw")?;
    if rest.is_empty() {
        return Some("");
    }
    let first = rest.chars().next()?;
    super::tokens::whitespace(first).then(|| rest.trim_start_matches(super::tokens::whitespace))
}

fn active_session(s: &State) -> Option<(String, String)> {
    if s.screen.is_launcher()
        || s.no_session_composer_active()
        || !matches!(s.phase, Phase::Ready | Phase::Streaming)
    {
        return None;
    }
    let backend = s.composer.picker.backend()?;
    if backend.workspace.is_empty() || backend.session.is_empty() {
        return None;
    }
    Some((backend.workspace.clone(), backend.session.clone()))
}

pub(crate) fn can_launch(s: &State) -> bool {
    active_session(s).is_some()
}

/// Opens `/btw` and optionally starts a side generation. Returns `false` if a second question
/// cannot be accepted yet (caller keeps the composer draft), mirroring `usePromptAside.ts`.
pub(crate) fn launch(s: &mut State, args: &str, tx: &mut Tx) -> bool {
    let Some(session) = active_session(s) else {
        return false;
    };
    s.composer.aside.bound = Some(session);
    s.composer.aside.open = true;
    let trimmed = args.trim();
    if trimmed.is_empty() {
        let target = if s.composer.aside.pending() {
            "composer-btw-close"
        } else {
            "composer-btw-question"
        };
        tx.focus_when_shown(target, false);
        return true;
    }
    if s.composer.aside.pending() {
        return false;
    }
    s.composer.aside.question = TextEdit::new(trimmed);
    ask(s, tx);
    true
}

pub(crate) fn ask(s: &mut State, tx: &mut Tx) {
    let text = s.composer.aside.question.text.trim().to_owned();
    if text.is_empty() || s.composer.aside.pending() {
        return;
    }
    let Some(session) = active_session(s) else {
        return;
    };
    let Some(backend) = s.composer.picker.backend().cloned() else {
        return;
    };
    s.composer.aside.cancel();
    s.composer.aside.bound = Some(session.clone());
    s.composer.aside.answer.clear();
    s.composer.aside.error = None;
    s.composer.aside.copied = false;
    s.composer.aside.copy_failed = false;
    #[cfg(target_arch = "wasm32")]
    {
        s.composer.aside.copying = None;
    }
    let (cancel, cancelled) = bounded(1);
    let (done, replies) = bounded(1);
    s.composer.aside.pending = Some(PendingAsk {
        scope: Rc::downgrade(&s.input_scope),
        session,
        cancel,
        replies,
    });
    tx.focus_when_shown("composer-btw-close", false);
    let wake = s.wake.clone();
    platform::spawn(async move {
        let outcome = platform::reads::cancellable(&cancelled, backend.ask_btw(&text)).await;
        if let Some(result) = outcome {
            let reply = result.map(|answer| answer.text).map_err(|_| ());
            let _ = done.send(reply).await;
            wake();
        }
    });
}

pub(crate) fn cancel(s: &mut State) {
    s.composer.aside.cancel();
}

pub(crate) fn close(s: &mut State, tx: &mut Tx) {
    s.composer.aside.cancel();
    s.composer.aside.open = false;
    s.composer.aside.copied = false;
    s.composer.aside.copy_failed = false;
    tx.focus("composer", false);
}

fn copy_answer(s: &mut State, tx: &mut Tx) {
    let answer = s.composer.aside.answer.clone();
    if answer.is_empty() {
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        tx.copy(answer);
        s.composer.aside.copied = true;
        s.composer.aside.copy_failed = false;
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = tx;
        let (done, replies) = bounded(1);
        let wake = s.wake.clone();
        s.composer.aside.copying = Some(PendingCopy {
            answer: answer.clone(),
            replies,
        });
        platform::diagnostics::copy(&answer, move |ok| {
            let _ = done.try_send(ok);
            wake();
        });
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    let current = active_session(s);
    if s.composer.aside.bound.is_some() && s.composer.aside.bound != current {
        s.composer.aside.bound = current.clone();
        s.composer.aside.close_and_reset();
        changed = true;
    } else if current.is_none() && s.composer.aside.pending() {
        s.composer.aside.cancel();
        changed = true;
    }

    if let Some(pending) = &s.composer.aside.pending {
        if let Ok(result) = pending.replies.try_recv() {
            let valid = pending.scope.ptr_eq(&Rc::downgrade(&s.input_scope))
                && current.as_ref() == Some(&pending.session);
            s.composer.aside.pending = None;
            if valid {
                match result {
                    Ok(text) => {
                        let trimmed = text.trim();
                        if trimmed.is_empty() {
                            s.composer.aside.error = Some(AsideError::Empty);
                            layout::announce_alert(tx, t(AsideError::Empty.key()));
                        } else {
                            s.composer.aside.answer = trimmed.to_owned();
                            s.composer.aside.error = None;
                        }
                    }
                    Err(()) => {
                        s.composer.aside.error = Some(AsideError::Failed);
                        layout::announce_alert(tx, t(AsideError::Failed.key()));
                    }
                }
                s.composer.aside.copied = false;
                s.composer.aside.copy_failed = false;
            }
            changed = true;
        } else if pending.replies.is_closed() {
            s.composer.aside.pending = None;
            changed = true;
        }
    }

    #[cfg(target_arch = "wasm32")]
    if let Some(copying) = &s.composer.aside.copying {
        if let Ok(ok) = copying.replies.try_recv() {
            let same = copying.answer == s.composer.aside.answer;
            s.composer.aside.copying = None;
            if same {
                s.composer.aside.copied = ok;
                s.composer.aside.copy_failed = !ok;
            }
            changed = true;
        } else if copying.replies.is_closed() {
            s.composer.aside.copying = None;
            changed = true;
        }
    }

    changed
}

fn question_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if s.composer.aside.question.is_composing() {
        return false;
    }
    if event.key == Key::Escape && event.mods == rune::Mods::default() {
        if !tx.key_repeat() {
            close(s, tx);
        }
        return true;
    }
    if crate::settings::matches_shortcut(s, "aside-send", event, tx)
        || (event.key == Key::Enter
            && (event.mods.ctrl || event.mods.cmd)
            && !event.mods.alt
            && !event.mods.shift)
    {
        if !tx.key_repeat() {
            ask(s, tx);
        }
        return true;
    }
    false
}

pub(crate) fn view(s: &State) -> Option<El> {
    if !s.composer.aside.open {
        return None;
    }
    let scope = s.input_scope.clone();
    let edit_scope = scope.clone();
    let key_scope = scope.clone();
    let measured = s.tool_diff_preferences.composer_bounds.get()[2];
    let width = if measured.is_finite() && measured > 0.0 {
        measured
    } else {
        s.shell.width()
    };
    let compact = width < theme_composer::COMPACT_PADDING_BREAKPOINT;
    let ask_help = crate::settings::with_shortcut_label(s, t("promptInput.btw.ask"), "aside-send");
    let copy_label = t(if s.composer.aside.copied {
        "promptInput.btw.copied"
    } else {
        "promptInput.btw.copy"
    });
    Some(theme_aside::window(
        theme_aside::Props {
            title: t("promptInput.btw.title"),
            close_label: t("promptInput.btw.close"),
            question_label: t("promptInput.btw.question"),
            ask_label: t("promptInput.btw.ask"),
            ask_help,
            loading_label: t("promptInput.btw.loading"),
            cancel_label: t("promptInput.btw.cancel"),
            answer_label: t("promptInput.btw.answer"),
            copy_label,
            copy_failed_label: t("promptInput.btw.copyFailed"),
            question: &s.composer.aside.question,
            can_ask: !s.composer.aside.pending()
                && !s.composer.aside.question.text.trim().is_empty()
                && can_launch(s),
            pending: s.composer.aside.pending(),
            error: s.composer.aside.error.map(|err| t(err.key())),
            answer: &s.composer.aside.answer,
            copy_failed: s.composer.aside.copy_failed,
            compact,
        },
        move |s: &mut State| {
            if s.current_scope(&edit_scope) {
                &mut s.composer.aside.question
            } else {
                &mut s.rejected_edit
            }
        },
        move |s: &mut State, event, tx| s.current_scope(&key_scope) && question_key(s, event, tx),
        screen::action_tx(&scope, ask),
        screen::action_tx(&scope, |s, _| cancel(s)),
        screen::action_tx(&scope, copy_answer),
        screen::action_tx(&scope, close),
    ))
}
