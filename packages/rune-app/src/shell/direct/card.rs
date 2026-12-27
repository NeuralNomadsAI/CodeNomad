//! One message of a thread: its Markdown body, copy, retry and choice actions.
use super::{forms, images, retry_failed_message, submit_choice_reply};
use crate::{
    State, screen,
    strings::{locale, t},
};
use codenomad_client::direct::{DeliveryStatus, DirectMessage, MessageKind, Sender, SourceRef};
use rune::{El, Tx};
use rune_theme_codenomad::{
    attachment, layout::Layout, markdown, shell::direct as theme, transcript,
};
use std::{borrow::Cow, rc::Rc};

pub(super) fn message(
    s: &State,
    msg: &DirectMessage,
    agent_author: &str,
    active_ask_id: Option<&str>,
    sending: bool,
    scope: &Rc<()>,
) -> El {
    let from_user = msg.sender == Sender::User;
    let author = if from_user {
        t("messageItem.speaker.you")
    } else {
        agent_author
    };
    let card = msg.form.as_ref();
    let kind_badge = if from_user {
        None
    } else if let Some(settled) = card.and_then(forms::settled_badge) {
        Some(settled)
    } else {
        match msg.kind {
            MessageKind::Question => Some(t("direct.badge.question")),
            MessageKind::Decision => Some(t("direct.badge.decision")),
            _ => None,
        }
    };
    let source_badge = msg.source_ref.as_ref().map(format_source_ref);
    let time = super::view::format_hhmm(msg.created_at);
    let delivery = msg.delivery.as_ref().and_then(|d| match d.status {
        DeliveryStatus::Failed => Some((theme::DeliveryTone::Failed, t("direct.delivery.failed"))),
        DeliveryStatus::Pending | DeliveryStatus::Delivered => None,
    });
    let is_failed = msg
        .delivery
        .as_ref()
        .is_some_and(|d| d.status == DeliveryStatus::Failed);
    // A retry carries the files again, which the server does not keep.
    let has_files = msg.files.is_empty()
        || msg
            .client_message_id
            .as_deref()
            .is_some_and(|id| s.shell.direct.files.sent(id).len() == msg.files.len());
    let (retry_label, on_retry): (Option<&str>, Option<Box<dyn Fn(&mut State, &mut Tx)>>) =
        if from_user && is_failed && has_files {
            let tid = msg.thread_id.clone();
            let retry_msg = msg.clone();
            let scope = scope.clone();
            (
                Some(t("direct.retry")),
                Some(Box::new(move |s: &mut State, tx: &mut Tx| {
                    if s.current_scope(&scope) {
                        retry_failed_message(s, tid.clone(), retry_msg.clone(), tx);
                    }
                })),
            )
        } else {
            (None, None)
        };

    let choices = if !from_user && active_ask_id == Some(msg.id.as_str()) {
        msg.choices
            .iter()
            .map(|c| {
                let tid = msg.thread_id.clone();
                let mid = msg.id.clone();
                let cid = c.id.clone();
                let clabel = c.label.clone();
                let sref = msg.source_ref.clone();
                let scope = scope.clone();
                theme::ChoiceAction {
                    id: c.id.clone(),
                    label: c.label.clone(),
                    disabled: sending || s.shell.direct.unread.contains(&msg.thread_id),
                    invoke: Box::new(move |s: &mut State, tx: &mut Tx| {
                        if s.current_scope(&scope) {
                            submit_choice_reply(
                                s,
                                tid.clone(),
                                mid.clone(),
                                cid.clone(),
                                clabel.clone(),
                                sref.clone(),
                                tx,
                            );
                        }
                    }),
                }
            })
            .collect()
    } else {
        Vec::new()
    };

    let mut body = card
        .and_then(|card| forms::view(s, &msg.thread_id, card, scope))
        .unwrap_or_else(|| prose(s, &msg.id, &shown(msg)));
    if !msg.files.is_empty() {
        let files = attachment::attachments_row().children(
            msg.files
                .iter()
                .enumerate()
                .map(|(index, file)| images::file(s, msg, index, file, scope)),
        );
        body = if msg.text.is_empty() {
            files
        } else {
            rune::col().full_width().child(body).child(files)
        };
    }
    theme::message_card(theme::MessageCard {
        id: &msg.id,
        from_user,
        author,
        kind_badge,
        source_badge,
        body,
        copy: (!msg.text.is_empty()).then(|| copy(msg, scope)),
        time: &time,
        delivery,
        retry_label,
        retry_disabled: sending,
        on_retry,
        choices,
    })
}

/// The text a card shows: an answered question's answers, else the message.
fn shown(msg: &DirectMessage) -> Cow<'_, str> {
    match msg.form.as_ref().and_then(forms::answered_text) {
        Some(answered) => Cow::Owned(answered),
        None => Cow::Borrowed(&msg.text),
    }
}

/// Markdown as the transcript draws it, without images. It is parsed again only when something
/// it shows changes: typing in the prompt and polling reuse it.
pub(super) fn prose(s: &State, id: &str, source: &str) -> El {
    let scope = s.input_scope.clone();
    let locale = locale();
    let view = &s.shell.direct.view;
    let generation = s.shell.direct.generation;
    let stamp = (
        source,
        locale,
        Rc::as_ptr(&scope) as usize,
        view,
        generation,
    );
    markdown::hold_frame(format!("direct-md-{id}"), stamp, || {
        let code_scope = scope.clone();
        let diff_scope = scope.clone();
        let code_id = id.to_owned();
        let diff_id = id.to_owned();
        let view = view.clone();
        let current = move |s: &State| {
            s.current_scope(&scope)
                && s.shell.direct.opened
                && s.shell.direct.generation == generation
                && s.shell.direct.view == view
        };
        let menu = crate::links::context(
            locale,
            current.clone(),
            super::link_kind,
            super::follow_link,
        );
        markdown::prose::<State>(
            source,
            false,
            false,
            true,
            None,
            move |s, href, tx| {
                if current(s)
                    && let Some(external) = crate::links::external_click(s, tx)
                {
                    super::follow_link(s, href, external, tx);
                }
            },
            menu,
            |_| None,
            |_, _| true,
            move |body, frame| {
                let key = format!("direct-code-{code_id}-{}-copy", frame.index);
                let copy = code_copy(&code_scope, frame.source).key(key);
                transcript::code_block_frame(frame.language, vec![copy], body)
            },
            move |body, frame| {
                let key = format!("direct-diff-{diff_id}-{}-copy", frame.index);
                let copy = code_copy(&diff_scope, frame.source).key(key);
                transcript::code_block_frame(Some(t("toolCall.diff.label")), vec![copy], body)
            },
        )
    })
}

fn code_copy(scope: &Rc<()>, source: &str) -> El {
    let source = source.to_owned();
    markdown::copy_button(
        t("markdown.codeBlock.copy.label"),
        screen::action_tx(scope, move |_, tx| put(&source, tx)),
    )
}

/// The transcript's message copy. The text is read at the press, not copied on every frame.
fn copy(msg: &DirectMessage, scope: &Rc<()>) -> El {
    let (thread, id) = (msg.thread_id.clone(), msg.id.clone());
    transcript::copy_action(
        t("messageItem.actions.copy"),
        screen::action_tx(scope, move |s: &mut State, tx| {
            let text = s.shell.direct.details.get(&thread).and_then(|detail| {
                let message = detail.messages.iter().find(|m| m.id == id)?;
                Some(shown(message).into_owned())
            });
            if let Some(text) = text {
                put(&text, tx);
            }
        }),
    )
    .key(format!("direct-copy-{}", msg.id))
}

fn put(text: &str, tx: &mut Tx) {
    crate::clipboard_epoch::note_clipboard_write();
    tx.copy(text);
}

fn format_source_ref(source: &SourceRef) -> String {
    let short_id: String = source.id.chars().take(12).collect();
    if source.kind == "mission-run" {
        format!("{} · {short_id}", t("direct.source.missionRun"))
    } else {
        format!("{} · {short_id}", source.kind)
    }
}
