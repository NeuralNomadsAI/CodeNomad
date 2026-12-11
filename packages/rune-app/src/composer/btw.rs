//! Ephemeral `/btw` side-question window controller (`PromptAsideWindow.tsx` + `usePromptAside.ts`).
use crate::{Phase, State, chat::links, platform, screen, strings::t};
use codenomad_client::{Receiver, Sender, bounded};
use rune::{El, Key, KeyEvent, Tx, edit::TextEdit};
use rune_theme_codenomad::{
    composer::aside as theme_aside, floating_window::FloatingWindow, layout, markdown, transcript,
};
use std::{
    collections::HashSet,
    rc::{Rc, Weak},
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum AsideError {
    Empty,
    Failed(Option<String>),
}

impl AsideError {
    fn key(&self) -> &'static str {
        match self {
            Self::Empty => "promptInput.btw.empty",
            Self::Failed(_) => "promptInput.btw.failed",
        }
    }

    fn text(&self) -> String {
        match self {
            Self::Empty => t("promptInput.btw.empty").to_owned(),
            Self::Failed(Some(detail)) if !detail.trim().is_empty() => detail.clone(),
            Self::Failed(_) => t("promptInput.btw.failed").to_owned(),
        }
    }
}

struct PendingAsk {
    scope: Weak<()>,
    session: (String, String),
    cancel: Sender<()>,
    replies: Receiver<Result<String, Option<String>>>,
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
    unwrapped_code: HashSet<usize>,
    floating: FloatingWindow,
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
        self.unwrapped_code.clear();
        self.floating.reset();
        #[cfg(target_arch = "wasm32")]
        {
            self.copying = None;
        }
    }

    #[cfg(test)]
    pub(crate) fn error_key(&self) -> Option<&'static str> {
        self.error.as_ref().map(AsideError::key)
    }

    #[cfg(test)]
    pub(crate) fn error_text(&self) -> Option<String> {
        self.error.as_ref().map(AsideError::text)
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

fn bound_session(s: &State) -> Option<(String, String)> {
    if s.screen.is_launcher()
        || s.no_session_composer_active()
        || !matches!(
            s.phase,
            Phase::Ready
                | Phase::Streaming
                | Phase::StreamDisconnected { .. }
                | Phase::Reconnecting
        )
    {
        return None;
    }
    let backend = s.composer.picker.backend()?;
    if backend.workspace.is_empty() || backend.session.is_empty() {
        return None;
    }
    Some((backend.workspace.clone(), backend.session.clone()))
}

fn active_session(s: &State) -> Option<(String, String)> {
    if !matches!(s.phase, Phase::Ready | Phase::Streaming) {
        return None;
    }
    bound_session(s)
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
    if s.stream_offline {
        tx.focus_when_shown("composer-btw-question", false);
        return true;
    }
    ask(s, tx);
    true
}

pub(crate) fn ask(s: &mut State, tx: &mut Tx) {
    let text = s.composer.aside.question.text.trim().to_owned();
    if text.is_empty() || s.composer.aside.pending() || s.stream_offline {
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
    s.composer.aside.unwrapped_code.clear();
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
            let reply = result
                .map(|answer| answer.text)
                .map_err(|err| err.server_message().map(str::to_owned));
            let _ = done.send(reply).await;
            wake();
        }
    });
}

pub(crate) fn cancel(s: &mut State, tx: &mut Tx) {
    s.composer.aside.cancel();
    if s.composer.aside.open {
        tx.focus_when_shown("composer-btw-question", false);
    }
}

pub(crate) fn close(s: &mut State, tx: &mut Tx) {
    let restore_composer =
        s.composer_active() && (tx.focused().is_none() || tx.focus_within("composer-btw-window"));
    s.composer.aside.cancel();
    s.composer.aside.open = false;
    s.composer.aside.copied = false;
    s.composer.aside.copy_failed = false;
    s.composer.aside.floating.reset();
    if restore_composer {
        tx.focus("composer", false);
    }
}

pub(crate) fn handle_escape(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !s.composer.aside.open
        || !s.composer_active()
        || crate::shell::shortcuts::modal_open(s)
        || s.shell.has_floating()
        || s.shell.header_menu_open
        || crate::settings::transcript_filters::is_open(s)
        || crate::composer::menu::more_open(s)
        || crate::shell::shortcuts::overlay_open(s)
        || s.status_services.background_shells.output_dialog.is_some()
        || crate::shell::shortcuts::any_editor_composing(s)
        || event.key != Key::Escape
        || event.mods != rune::Mods::default()
    {
        return false;
    }
    if !tx.key_repeat() {
        close(s, tx);
    }
    true
}

pub(crate) fn measure(s: &mut State, bounds: [f32; 4]) -> bool {
    s.composer.aside.floating.set_host_bounds(bounds) && s.composer.aside.open
}

fn copy_answer(s: &mut State, tx: &mut Tx) {
    let answer = s.composer.aside.answer.clone();
    if answer.is_empty() {
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        crate::chat::tools::children::note_clipboard_write();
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
    let current = bound_session(s);
    if s.composer.aside.bound.is_some() && s.composer.aside.bound != current {
        s.composer.aside.bound = current.clone();
        s.composer.aside.close_and_reset();
        changed = true;
    } else if (active_session(s).is_none() || s.stream_offline) && s.composer.aside.pending() {
        let restore_question = tx.focused().is_none() || tx.focus_within("composer-btw-window");
        s.composer.aside.cancel();
        if s.composer.aside.open && restore_question {
            tx.focus_when_shown("composer-btw-question", false);
        }
        changed = true;
    }

    if let Some(pending) = &s.composer.aside.pending {
        if let Ok(result) = pending.replies.try_recv() {
            let valid = pending.scope.ptr_eq(&Rc::downgrade(&s.input_scope))
                && current.as_ref() == Some(&pending.session);
            let cancel_focused = tx.focus_within("composer-btw-cancel");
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
                            s.composer.aside.unwrapped_code.clear();
                        }
                    }
                    Err(detail) => {
                        let err = AsideError::Failed(detail);
                        let msg = err.text();
                        s.composer.aside.error = Some(err);
                        layout::announce_alert(tx, &msg);
                    }
                }
                s.composer.aside.copied = false;
                s.composer.aside.copy_failed = false;
            }
            if s.composer.aside.open && cancel_focused {
                let target = if !s.composer.aside.answer.is_empty() {
                    "composer-btw-answer"
                } else {
                    "composer-btw-question"
                };
                tx.focus_when_shown(target, tx.focus_visible());
            }
            changed = true;
        } else if pending.replies.is_closed() {
            let valid = pending.scope.ptr_eq(&Rc::downgrade(&s.input_scope))
                && current.as_ref() == Some(&pending.session);
            let cancel_focused = tx.focus_within("composer-btw-cancel");
            s.composer.aside.pending = None;
            if valid {
                let err = AsideError::Failed(None);
                let msg = err.text();
                s.composer.aside.error = Some(err);
                layout::announce_alert(tx, &msg);
            }
            if s.composer.aside.open && cancel_focused {
                tx.focus_when_shown("composer-btw-question", tx.focus_visible());
            }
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

fn toggle_code_wrap(s: &mut State, index: usize) {
    if !s.composer.aside.unwrapped_code.remove(&index) {
        s.composer.aside.unwrapped_code.insert(index);
    }
}

fn render_answer(s: &State) -> Option<El> {
    if s.composer.aside.answer.is_empty() {
        return None;
    }
    let scope = s.input_scope.clone();
    let link_scope = scope.clone();
    let code_scope = scope.clone();
    let diff_scope = scope;
    let active_locale = crate::strings::locale();
    let unwrapped = s.composer.aside.unwrapped_code.clone();
    Some(markdown::prose::<State>(
        &s.composer.aside.answer,
        false,
        false,
        true,
        None,
        links::on_open(link_scope.clone()),
        links::on_menu(link_scope, active_locale),
        links::help_for(s, active_locale),
        move |index, _| !unwrapped.contains(&index),
        move |card, frame| {
            let index = frame.index;
            let copy = markdown::copy_button(
                t("markdown.codeBlock.copy.label"),
                screen::action_tx(&code_scope, {
                    let source = frame.source.to_owned();
                    move |_, tx| {
                        crate::chat::tools::children::note_clipboard_write();
                        tx.copy(source.as_str());
                    }
                }),
            )
            .key(format!("composer-btw-code-{index}-copy"));
            let wrap = transcript::wrap_button(
                t(if frame.wrapped {
                    "markdown.codeBlock.wrap.disable"
                } else {
                    "markdown.codeBlock.wrap.enable"
                }),
                frame.wrapped,
                false,
                screen::action(&code_scope, move |s| toggle_code_wrap(s, index)),
            )
            .key(format!("composer-btw-code-{index}-wrap"));
            transcript::code_block_frame(frame.language, vec![wrap, copy], card)
        },
        move |card, frame| {
            let copy = markdown::copy_button(
                t("markdown.codeBlock.copy.label"),
                screen::action_tx(&diff_scope, {
                    let source = frame.source.to_owned();
                    move |_, tx| {
                        crate::chat::tools::children::note_clipboard_write();
                        tx.copy(source.as_str());
                    }
                }),
            )
            .key(format!("composer-btw-diff-{}-copy", frame.index));
            transcript::code_block_frame(Some(t("toolCall.diff.label")), vec![copy], card)
        },
    ))
}

pub(crate) fn overlay(s: &State, layer: &mut Vec<El>) {
    if !s.composer.aside.open {
        return;
    }
    let scope = s.input_scope.clone();
    let edit_scope = scope.clone();
    let key_scope = scope.clone();
    let escape_scope = scope.clone();
    let measured = s.composer.aside.floating.viewport();
    let viewport = if measured[0] > 0.0 && measured[1] > 0.0 {
        measured
    } else {
        let w = s.shell.width();
        let h = s.composer.resize_viewport_height.get();
        [
            if w.is_finite() && w > 0.0 { w } else { 960.0 },
            if h.is_finite() && h > 0.0 { h } else { 720.0 },
        ]
    };
    let ask_help = crate::settings::with_shortcut_label(s, t("promptInput.btw.ask"), "aside-send");
    let copy_label = t(if s.composer.aside.copied {
        "promptInput.btw.copied"
    } else {
        "promptInput.btw.copy"
    });
    let error_text = s.composer.aside.error.as_ref().map(AsideError::text);
    let answer_content = render_answer(s);
    let drag_scope = scope.clone();
    theme_aside::overlay(
        theme_aside::Props {
            title: t("promptInput.btw.title"),
            description: t("promptInput.btw.commandDescription"),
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
                && !s.stream_offline
                && can_launch(s),
            pending: s.composer.aside.pending(),
            error: error_text.as_deref(),
            has_answer: answer_content.is_some(),
            copy_failed: s.composer.aside.copy_failed,
            viewport,
            rtl: rune_theme_codenomad::catalogue::direction(crate::strings::locale()) == "rtl",
        },
        answer_content,
        &s.composer.aside.floating,
        move |s: &mut State, gesture, tx| {
            if s.current_scope(&drag_scope) {
                s.composer.aside.floating.drag(gesture, tx);
            }
        },
        move |s: &mut State| {
            if s.current_scope(&edit_scope) {
                &mut s.composer.aside.question
            } else {
                &mut s.rejected_edit
            }
        },
        move |s: &mut State, event, tx| s.current_scope(&key_scope) && question_key(s, event, tx),
        move |s: &mut State, event, tx| {
            s.current_scope(&escape_scope) && handle_escape(s, event, tx)
        },
        screen::action_tx(&scope, ask),
        screen::action_tx(&scope, cancel),
        screen::action_tx(&scope, copy_answer),
        screen::action_tx(&scope, close),
        layer,
    );
}
