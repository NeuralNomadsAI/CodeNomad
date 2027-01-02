use super::super::{
    attachments, document, message_actions, reading, transcript::format_message_timestamp,
};
use super::{pending_row, restore_draft};
use crate::{
    State,
    content::Part,
    screen,
    strings::{format_locale, t},
};
use codenomad_client::{inbox::QueuedPrompt, prompt::Delivery};
use rune::{El, col};
use rune_theme_codenomad::{
    Space, attachment, form_controls,
    layout::{self, Layout},
    markdown::{self, ProseAccent},
    transcript,
};

pub(in crate::chat) fn message(s: &State, item: &QueuedPrompt, touch: bool) -> El {
    let id = &item.id;
    let timestamp = item
        .created
        .and_then(|ms| format_message_timestamp(ms as f64, format_locale()));
    let badge = Some(match item.delivery {
        Delivery::Queue => transcript::queued_badge(t("messageItem.status.queued"))
            .key(format!("queued-badge-{id}")),
        Delivery::Steer => transcript::queued_badge(t("promptQueue.delivery.steer"))
            .key(format!("steer-badge-{id}")),
    });
    let focused = s
        .transcript_display
        .focused_key()
        .and_then(focused_action_owner)
        == Some(id.as_str());
    let reveal = touch || message_actions::queued_actions_open(s, id) || focused;
    let header = transcript::message_header_with_status(
        true,
        t("messageItem.speaker.you"),
        timestamp.as_deref(),
        badge,
        message_actions::queued_actions(s, item, touch),
        reveal,
    );
    let mut view = transcript::message_card(id.clone(), true, header);
    if !item.text.is_empty() {
        let key = format!("body-{id}");
        let text_claimed = std::cell::Cell::new(false);
        view = view.child(reading::passage(
            s,
            markdown::with_prose_accent(ProseAccent::User, || {
                document::prose_claimed(
                    s,
                    id,
                    key.clone(),
                    &item.text,
                    false,
                    None,
                    Some(&text_claimed),
                )
            }),
            id,
            key,
            None,
            None,
        ));
    }
    let mut files = Vec::new();
    {
        let _gallery = super::super::media::GalleryScope::enter(&s.transcript_display.pictures);
        for part in &item.parts {
            match part {
                Part::Skill(skill) => view = view.child(attachments::skill_chip(skill)),
                Part::File(file) => files.push(attachments::queued_file_chip(s, id, file)),
                _ => {}
            }
        }
    }
    if !files.is_empty() {
        view = view.child(attachment::attachments_row().children(files));
    }
    let queue = &s.transcript_display.queue;
    if let Some(error) = queue.error
        && queue.error_item.as_deref() == Some(id)
    {
        view = view.child(error_view(error));
    }
    view
}

pub(in crate::chat) fn focused_action_owner(key: &str) -> Option<&str> {
    key.strip_prefix("queued-copy-")
        .or_else(|| key.strip_prefix("queued-delivery-"))
        .or_else(|| key.strip_prefix("queued-edit-"))
        .or_else(|| key.strip_prefix("queued-remove-"))
        .or_else(|| {
            key.strip_prefix("queued-actions-")?
                .strip_suffix(":trigger")
        })
}

fn recovery_preview(saved: &str) -> String {
    let mut snippet = String::new();
    let mut chars = 0usize;
    let mut truncated = false;
    for word in saved.split_whitespace() {
        if !snippet.is_empty() {
            if chars + 1 > 120 {
                truncated = true;
                break;
            }
            snippet.push(' ');
            chars += 1;
        }
        for ch in word.chars() {
            if chars >= 120 {
                truncated = true;
                break;
            }
            snippet.push(ch);
            chars += 1;
        }
        if truncated {
            break;
        }
    }
    let label = t("promptQueue.actions.edit");
    let snippet = snippet.trim_end();
    if snippet.is_empty() {
        label.to_owned()
    } else if truncated {
        format!("{label} · {snippet}…")
    } else {
        format!("{label} · {snippet}")
    }
}

pub(in crate::chat) fn recovery(s: &State) -> Option<El> {
    let saved = s.transcript_display.queue.saved_edit.as_ref()?;
    let copy_text = saved.clone();
    let preview = recovery_preview(saved);
    Some(
        col()
            .key("queued-edit-recovery")
            .role("region")
            .label(t("promptQueue.actions.edit"))
            .full_width()
            .separate(Space::Xs)
            .child(form_controls::field_description(&preview).key("queued-edit-preview"))
            .child(
                layout::action_row()
                    .child(
                        layout::button_tx(
                            t("promptQueue.actions.edit"),
                            s.composer.device.busy(),
                            screen::action_tx(&s.input_scope, |s, tx| {
                                if s.composer.device.busy() {
                                    return;
                                }
                                if let Some(text) = s.transcript_display.queue.saved_edit.take() {
                                    restore_draft(s, &text, tx);
                                }
                            }),
                        )
                        .key("queued-edit-restore"),
                    )
                    .child(
                        layout::button_tx(
                            t("messageItem.actions.copy"),
                            false,
                            screen::action_tx(&s.input_scope, move |_, tx| {
                                tx.copy(copy_text.clone());
                            }),
                        )
                        .key("queued-edit-copy"),
                    )
                    .child(
                        layout::button(
                            t("promptQueue.actions.cancelEdit"),
                            false,
                            screen::action(&s.input_scope, |s| {
                                s.transcript_display.queue.saved_edit = None;
                            }),
                        )
                        .key("queued-edit-discard"),
                    ),
            ),
    )
}

pub(in crate::chat) fn error(s: &State) -> Option<El> {
    let queue = &s.transcript_display.queue;
    queue
        .error
        .filter(|_| {
            queue
                .error_item
                .as_deref()
                .and_then(|id| pending_row(s, id))
                .is_none()
        })
        .map(error_view)
}

fn error_view(error: &'static str) -> El {
    rune_theme_codenomad::feedback::inline_error(t(error)).key("queued-prompt-error")
}
