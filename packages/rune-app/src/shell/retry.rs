use crate::{State, strings, workspace};
use rune::El;
use rune_theme_codenomad::feedback::{Feedback, FeedbackTone};

impl super::Panels {
    pub(crate) fn retry_notice(&self, s: &State) -> Option<El> {
        let session = workspace::active_session(s)?;
        let workspace::SessionRowStatus::Retrying {
            seconds, details, ..
        } = workspace::session_badge_state(s, session)?
        else {
            return None;
        };
        if seconds == 0 || s.screen.is_launcher() {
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
        let locale = strings::locale();
        let when = super::status_usage::date::short_local(details.next_ms as f64, locale)
            .map(|time| strings::t("sessionList.status.retryAt").replace("{time}", &time))
            .unwrap_or_else(|| super::sidebar::format_retrying_in(locale, seconds));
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
