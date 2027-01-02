use super::session_actions;
use crate::{State, strings, workspace};
use rune::El;
use rune_theme_codenomad::{
    button::Button,
    feedback::{Feedback, FeedbackTone},
};

impl super::Panels {
    pub(crate) fn retry_notice(&self, s: &State) -> Option<El> {
        let session = workspace::active_session(s)?;
        if s.screen.is_launcher() {
            return None;
        }
        // One notice at most: OpenCode's live retry, else the server's wait on an idle conversation.
        let (seconds, details) = match workspace::session_badge_state(s, session) {
            Some(workspace::SessionRowStatus::Retrying {
                seconds, details, ..
            }) => (seconds, details),
            None | Some(workspace::SessionRowStatus::Idle) => return quota_wait_notice(s, session),
            _ => return None,
        };
        if seconds == 0 {
            return None;
        }
        // The composer may already point at a different model.
        let provider = details.assistant_id.as_deref().and_then(|id| {
            let backend = s.transcript_display.messages.backend()?;
            (backend.session == session).then_some(())?;
            backend.message_meta(id)?.provider_id
        });
        let mut parts = Vec::new();
        if let Some(id) = provider
            .filter(|id| !id.is_empty() && id.len() <= 100 && !id.contains(char::is_control))
        {
            parts.push(id);
        }
        if details.quota {
            parts.push(strings::t("sessionList.status.quota").to_owned());
        } else if !details.message.is_empty() {
            let mut reason = details
                .message
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if let Some((end, _)) = reason.char_indices().nth(120) {
                reason.truncate(end);
                reason.push('…');
            }
            parts.push(reason);
        }
        let when = retry_at(details.next_ms)
            .unwrap_or_else(|| super::sidebar::format_retrying_in(strings::locale(), seconds));
        parts.push(when);
        Some(
            Feedback::banner(FeedbackTone::Warning, parts.join(" · "))
                .key("session-retry-notice")
                .role("status")
                .wrap_anywhere()
                .build(),
        )
    }
}

fn retry_at(millis: u64) -> Option<String> {
    super::status_usage::date::short_local(millis as f64, strings::format_locale())
        .map(|time| strings::t("sessionList.status.retryAt").replace("{time}", &time))
}

/// The restart the server holds until the quota resets, with a way to call it off.
fn quota_wait_notice(s: &State, session: &str) -> Option<El> {
    let watch = s.screen.launcher()?.catalogue_watch.as_ref()?;
    let wait = watch.quota_wait(session)?;
    let mut parts = vec![
        wait.integration,
        strings::t("sessionList.status.quota").to_owned(),
    ];
    parts.extend(retry_at(wait.at));
    let session = session.to_owned();
    let cancel = Button::ghost(strings::t("alertDialog.actions.cancel"))
        .key("session-quota-wait-cancel")
        .on_press(move |s: &mut State| session_actions::cancel_quota_wait(s, &session))
        .build();
    Some(
        Feedback::banner(FeedbackTone::Warning, parts.join(" \u{b7} "))
            .key("session-quota-wait-notice")
            .role("status")
            .wrap_anywhere()
            .action(cancel)
            .build(),
    )
}
