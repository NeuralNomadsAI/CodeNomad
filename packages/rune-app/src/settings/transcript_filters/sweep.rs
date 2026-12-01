use super::TranscriptRow as Row;
use crate::State;

pub(super) type Sweep = rune_theme_codenomad::toggle_sweep::Sweep<(Row, bool)>;

pub(super) fn mode(
    sweep: &Sweep,
    row: Row,
    saved: &'static str,
    remembered: Option<&'static str>,
) -> &'static str {
    for column in [false, true] {
        if let Some(on) = sweep.preview(&(row, column)) {
            return desired(saved, column, on, remembered).unwrap_or(saved);
        }
    }
    saved
}

pub(super) fn click(s: &mut State, row: Row, expansion: bool) {
    let before = s.settings.shared.borrow().transcript_mode(row, true);
    apply(s, vec![(row, expansion)], !is_on(before, expansion));
}

pub(super) fn apply(s: &mut State, controls: Vec<(Row, bool)>, on: bool) {
    let filters = &mut s.settings.transcript_filters;
    let mut prefs = s.settings.shared.borrow_mut();
    if !prefs.transcript_ready() {
        return;
    }
    let batch: Vec<_> = controls
        .into_iter()
        .filter_map(|(row, expansion)| {
            let before = prefs.transcript_mode(row, true);
            let after = desired(
                before,
                expansion,
                on,
                filters.last_visible.get(&row).copied(),
            )?;
            if after == "hidden" {
                filters.last_visible.insert(row, before);
            }
            Some((row, after))
        })
        .collect();
    prefs.set_transcript_batch(batch);
}

fn desired(
    mode: &'static str,
    expansion: bool,
    on: bool,
    remembered: Option<&'static str>,
) -> Option<&'static str> {
    if expansion && mode == "hidden" || is_on(mode, expansion) == on {
        return None;
    }
    Some(match (expansion, on) {
        (true, true) => "expanded",
        (true, false) => "collapsed",
        (false, true) => remembered.unwrap_or("collapsed"),
        (false, false) => "hidden",
    })
}

fn is_on(mode: &str, expansion: bool) -> bool {
    if expansion {
        mode == "expanded"
    } else {
        mode != "hidden"
    }
}
