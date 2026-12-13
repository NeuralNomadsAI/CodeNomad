use rune::edit::{Mark, MarkRange, TextEdit};
use std::ops::Range;

pub(crate) fn insert_block(s: &mut crate::State, mut block: String, tx: &mut rune::Tx) -> bool {
    let (start, end) = s.draft.range();
    if start > 0 && !s.draft.text[..start].ends_with('\n') {
        block.insert(0, '\n');
    }
    // A quoted [Pasted #n] must never expand an attachment from this draft.
    let size = s.draft.text.len() - (end - start) + block.len();
    if size <= super::long_paste::MAX_INLINE_FALLBACK_BYTES {
        paste(&mut s.draft, &block);
        super::view::changed(s, tx);
    } else if !super::long_paste::insert(s, &block, tx) {
        return false;
    }
    tx.focus("composer", false);
    tx.scroll_into_view("composer");
    true
}

pub(super) fn paste(edit: &mut TextEdit, text: &str) {
    edit.undo_group(|edit| {
        let (start, _) = edit.range();
        edit.paste(text);
        let (end, _) = edit.range();
        if start < end {
            edit.set_selection(start, end);
            // Reuse the editor's code span so provenance follows edits and undo.
            edit.set_mark(Mark::Code);
            edit.set_caret(end);
        }
    });
}

pub(crate) fn ranges(edit: &TextEdit) -> impl Iterator<Item = Range<usize>> + '_ {
    edit.marks()
        .iter()
        .filter(|span| span.mark == Mark::Code)
        .map(MarkRange::range)
}

pub(crate) fn restore(edit: &mut TextEdit, spans: &[Range<usize>]) {
    edit.set_marks(
        spans
            .iter()
            .filter(|span| edit.text.get((*span).clone()).is_some())
            .map(|span| MarkRange::new(span.clone(), Mark::Code))
            .collect(),
    );
}

#[test]
fn inserting_a_block_replaces_only_the_selection_and_keeps_paste_references_literal() {
    let mut s = crate::init();
    s.draft = TextEdit::new("abcXYZdef");
    s.draft.set_selection(6, 3);
    insert_block(&mut s, "> [Pasted #1]\n\n".into(), &mut rune::Tx::default());
    assert_eq!(s.draft.text, "abc\n> [Pasted #1]\n\ndef");
    assert!(super::long_paste::active_tokens(&s.draft).next().is_none());
    s.draft.undo();
    assert_eq!(s.draft.text, "abcXYZdef");
}
