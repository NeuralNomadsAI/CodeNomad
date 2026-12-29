use super::is_open;
use crate::{
    State, screen,
    settings::Preferences,
    strings::{locale, t},
};
use rune::El;
use rune_theme_codenomad::{catalogue, shell::transcript_filters as theme, toggle_sweep::Timing};

pub(super) fn toggle(
    s: &State,
    prefs: &Preferences,
    key: &'static str,
    title: &str,
    visible: bool,
    touch: bool,
    disabled: bool,
) -> El {
    let sweep = &s.settings.transcript_filters.timeline_sweep;
    let available = visible && prefs.show_timeline();
    let on = available
        && sweep
            .preview(&key)
            .unwrap_or_else(|| prefs.timeline_visible(key));
    let label = catalogue::format(
        locale(),
        if on {
            "transcriptFilters.hideTimeline"
        } else {
            "transcriptFilters.showTimeline"
        },
        &[("name", title)],
    );
    let click = || {
        screen::action_tx(&s.input_scope, move |s: &mut State, _| {
            s.settings
                .shared
                .borrow_mut()
                .set_timeline_visibility([(key, !on)]);
        })
    };
    let disabled = disabled || !available;
    let button =
        theme::timeline_toggle(&label, on, disabled, t("commands.common.disabled"), click());
    if touch || disabled {
        return button;
    }
    let scope = s.input_scope.clone();
    sweep.control(
        button,
        "timeline",
        key,
        on,
        Timing::OnRelease,
        click(),
        move |s, keys, on, _| {
            if s.current_scope(&scope) && is_open(s) {
                s.settings
                    .shared
                    .borrow_mut()
                    .set_timeline_visibility(keys.into_iter().map(|key| (key, on)));
            }
        },
    )
}
