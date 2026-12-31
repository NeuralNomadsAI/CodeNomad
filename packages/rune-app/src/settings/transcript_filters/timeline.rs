use crate::State;

pub(super) type Sweep = rune_theme_codenomad::toggle_sweep::Sweep<&'static str>;

pub(super) fn click(s: &mut State, key: &'static str) {
    let before = s.settings.shared.borrow().timeline_visible(key, true);
    apply(s, vec![key], !before);
}

pub(super) fn apply(s: &mut State, controls: Vec<&'static str>, on: bool) {
    let mut prefs = s.settings.shared.borrow_mut();
    if !prefs.transcript_ready() {
        return;
    }
    prefs.set_timeline_visibility_batch(controls.into_iter().map(|key| (key, on)));
}
