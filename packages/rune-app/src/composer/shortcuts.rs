use crate::State;
use rune::{KeyEvent, Tx};

#[derive(Clone, Copy)]
pub(super) enum Action {
    Send,
    Alternate,
    Newline,
    ExitShell,
    Background,
    SessionAbort,
    Blur,
    PreviousUser,
    NextUser,
    PreviousPrompt,
    NextPrompt,
    Clear,
}

impl Action {
    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Send => "prompt-send",
            Self::Alternate => "prompt-alternate-send",
            Self::Newline => "prompt-newline",
            Self::ExitShell => "prompt-exit-shell",
            Self::Background => "session-background",
            Self::SessionAbort => "session-abort",
            Self::Blur => "prompt-blur",
            Self::PreviousUser => "user-message-prev",
            Self::NextUser => "user-message-next",
            Self::PreviousPrompt => "prompt-history-prev",
            Self::NextPrompt => "prompt-history-next",
            Self::Clear => "clear-input",
        }
    }

    pub(super) fn label(self, s: &State) -> Option<String> {
        let label = crate::settings::shortcut_label(s, self.id());
        (!label.is_empty()).then_some(label)
    }

    pub(super) fn matches(self, s: &State, event: &KeyEvent, tx: &Tx) -> bool {
        crate::settings::matches_shortcut(s, self.id(), event, tx)
    }
}

pub(crate) fn is_session_busy(s: &State) -> bool {
    !s.screen.is_launcher()
        && !crate::chat::reader::placement_pending(s)
        && (s.phase.running() || s.agent.as_ref().is_some_and(|a| a.running))
}

pub(in crate::composer) fn clear_idle_escape_abort(s: &mut State) {
    if s.composer.escape_abort_at.is_some() && !is_session_busy(s) {
        s.composer.escape_abort_at = None;
    }
}

pub(crate) fn confirm_escape_abort(s: &mut State, tx: &mut Tx) {
    if crate::chat::reader::placement_pending(s) {
        return;
    }
    const ESCAPE_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(1000);
    let now = codenomad_client::runtime::Instant::now();
    if let Some(first) = s.composer.escape_abort_at
        && now.duration_since(first) <= ESCAPE_DEBOUNCE
    {
        s.composer.escape_abort_at = None;
        super::interrupt(s, tx);
    } else {
        s.composer.escape_abort_at = Some(now);
        rune_theme_codenomad::layout::announce_polite(
            tx,
            crate::strings::t("hotkeys.action.session-abort"),
        );
    }
}
