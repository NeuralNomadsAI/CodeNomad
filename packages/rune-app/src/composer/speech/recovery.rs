use std::rc::Rc;

use rune::Tx;

use super::guard::DictationScope;
use crate::State;

pub(crate) fn recovered_transcript(s: &State) -> Option<&str> {
    let current = DictationScope::capture(s);
    s.composer
        .voice
        .recovered
        .as_ref()
        .filter(|saved| saved.scope.matches(&current) && !saved.text.is_empty())
        .map(|saved| saved.text.as_str())
}

pub(super) fn try_insert_transcript(s: &mut State, text: &str, tx: &mut Tx) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    if !super::super::can_insert_text(s) {
        return false;
    }
    super::super::recall::clear_recalled(s);
    s.draft.undo_group(|edit| {
        let (start, end) = edit.range();
        let prefix_space = start > 0
            && edit
                .text
                .get(..start)
                .and_then(|s| s.chars().next_back())
                .is_some_and(|ch| !ch.is_whitespace());
        let suffix_space = edit
            .text
            .get(end..)
            .and_then(|s| s.chars().next())
            .is_some_and(|ch| !ch.is_whitespace());
        let mut insert = String::with_capacity(trimmed.len() + 2);
        if prefix_space {
            insert.push(' ');
        }
        insert.push_str(trimmed);
        if suffix_space {
            insert.push(' ');
        }
        edit.insert(&insert);
    });
    super::super::view::changed(s, tx);
    if !s.shell.touch() {
        tx.focus("composer", false);
    }
    true
}

pub(crate) fn insert_recovered_transcript_for(
    s: &mut State,
    tx: &mut Tx,
    occurrence: Option<&Rc<()>>,
) {
    if !super::super::can_insert_text(s) {
        return;
    }
    let current = DictationScope::capture(s);
    if occurrence.is_some_and(|occ| {
        !s.composer
            .voice
            .recovered
            .as_ref()
            .is_some_and(|saved| Rc::ptr_eq(&saved.occurrence, occ))
    }) {
        return;
    }
    let Some(saved) = s.composer.voice.recovered.take() else {
        return;
    };
    if !saved.scope.matches(&current) {
        return;
    }
    if !try_insert_transcript(s, &saved.text, tx) {
        s.composer.voice.recovered = Some(saved);
        return;
    }
    if s.shell.touch() {
        rune_theme_codenomad::layout::clear_focus(tx);
    }
    tx.instant();
}

pub(crate) fn discard_recovered_transcript_for(
    s: &mut State,
    tx: &mut Tx,
    occurrence: Option<&Rc<()>>,
) {
    if occurrence.is_some_and(|occ| {
        !s.composer
            .voice
            .recovered
            .as_ref()
            .is_some_and(|saved| Rc::ptr_eq(&saved.occurrence, occ))
    }) {
        return;
    }
    if s.composer.voice.recovered.take().is_some() {
        if s.shell.touch() {
            rune_theme_codenomad::layout::clear_focus(tx);
        } else if !s.composer_editing_locked() {
            tx.focus("composer", false);
        }
        tx.instant();
    }
}
