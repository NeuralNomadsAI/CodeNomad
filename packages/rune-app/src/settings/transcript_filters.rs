use super::TranscriptRow;
use crate::State;
use rune::El;
use std::{
    cell::Cell,
    collections::BTreeMap,
    rc::{Rc, Weak},
};

mod sweep;
#[cfg(test)]
mod tests;
mod timeline;
mod view;

pub(crate) use view::{overlay, overlay_anchored, trigger};

pub(crate) const TRIGGER: &str = "transcript-filters-trigger";

#[derive(Default)]
pub(super) struct Filters {
    scope: Option<Weak<()>>,
    preset_open: Cell<bool>,
    last_visible: BTreeMap<TranscriptRow, &'static str>,
    sweep: sweep::Sweep,
    timeline_sweep: rune_theme_codenomad::toggle_sweep::Sweep<&'static str>,
}

impl Filters {
    pub(super) fn is_open(&self, scope: &Rc<()>) -> bool {
        self.scope
            .as_ref()
            .is_some_and(|owner| owner.ptr_eq(&Rc::downgrade(scope)))
    }

    pub(super) fn close_preset_menu(&self) {
        self.preset_open.set(false);
    }

    pub(super) fn preset_is_open(&self, scope: &Rc<()>) -> bool {
        self.is_open(scope) && self.preset_open.get()
    }
}

pub(crate) fn available(_s: &State) -> bool {
    true
}

pub(crate) fn is_open(s: &State) -> bool {
    s.settings.transcript_filters.is_open(&s.input_scope) && available(s)
}

pub(crate) fn open(s: &mut State) {
    if !available(s) {
        return;
    }
    s.settings.transcript_filters = Filters {
        scope: Some(Rc::downgrade(&s.input_scope)),
        ..Filters::default()
    };
    s.settings
        .shared
        .borrow_mut()
        .revalidate_transcript_on_open();
}

pub(crate) fn close(s: &mut State) {
    s.settings.transcript_filters = Filters::default();
}

pub(crate) fn initial_focus_target(s: &State) -> &'static str {
    let prefs = s.settings.shared.borrow();
    if prefs.transcript_ready() {
        "filters-preset-trigger"
    } else if prefs.transcript_error().is_some() && prefs.can_retry() {
        "filters-retry"
    } else {
        "transcript-filters"
    }
}

pub(crate) fn dismiss_on_escape(
    s: &State,
    cx: &rune::Cx<State>,
    body: El,
    fallback_anchor: &'static str,
) -> El {
    if !is_open(s) {
        return body;
    }
    let anchor = if cx.layout(TRIGGER).is_some() {
        TRIGGER
    } else {
        fallback_anchor
    };
    body.on_key_preview(move |s: &mut State, event, tx| {
        if !handle_escape(s, event, tx) {
            return false;
        }
        tx.focus(anchor, true);
        true
    })
}

pub(crate) fn handle_escape(s: &mut State, event: &rune::KeyEvent, tx: &mut rune::Tx) -> bool {
    if event.key != rune::Key::Escape
        || event.mods != rune::Mods::default()
        || tx.key_repeat()
        || !is_open(s)
        || s.settings.transcript_filters.preset_open.get()
    {
        return false;
    }
    close(s);
    true
}
