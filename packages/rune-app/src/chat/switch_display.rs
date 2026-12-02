//! A bounded, inert view of the departing conversation while its successor opens.
use crate::State;
use codenomad_client::backend::HistoryFence;
use rune::El;
use rune_theme_codenomad::{Space, layout::Layout};

pub(crate) struct Display {
    pub(crate) title: String,
    passages: Vec<(String, String)>,
    source: HistoryFence,
}

impl Display {
    pub(crate) fn capture(_s: &State) -> Option<Self> {
        // Never render stripped unformatted prose from the departing session during switches.
        None
    }

    pub(crate) fn view(&self) -> El {
        let passages = rune::col()
            .key("rows")
            .full_width()
            .remaining()
            .pad(Space::Lg)
            .separate(Space::Md)
            .scroll(rune::ScrollSpec { stick_bottom: true })
            .children(
                self.passages
                    .iter()
                    .map(|(key, text)| rune::text(text.as_str()).key(key.clone()).wrap()),
            )
            .inert()
            .a11y_hidden();
        let label = crate::strings::t("history.navigation.loading");
        rune::col()
            .full_width()
            .full_height()
            .child(passages)
            .child(rune_theme_codenomad::git_panel::note(label, "status"))
    }
}

pub(crate) fn current(s: &State) -> Option<&Display> {
    if crate::launcher::pending_selection(s).is_some() {
        return crate::launcher::departing_display(s).filter(|display| display.source.is_current());
    }
    if s.messages.is_empty()
        && !s.history_error
        && s.phase == crate::Phase::Loading
        && crate::timeline::conversation_shown(s)
    {
        let reader = s.reader.as_ref()?;
        if !reader.has_visible_window() {
            return reader
                .departing_display
                .as_deref()
                .filter(|display| display.source.is_current());
        }
    }
    None
}
