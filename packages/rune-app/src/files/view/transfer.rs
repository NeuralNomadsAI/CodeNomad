//! TextEdit lives in the document. Rune's selectable text belongs to the window.
use crate::{
    State,
    files::{
        Ui,
        presentation::{TransferSelection, WindowTransfer},
    },
};
use rune::Tx;

const RENDERED: &str = "file-rendered-scroll";
const SOURCE: &str = "file-source-text";

pub(in crate::files) fn capture(ui: &mut Ui, tx: &Tx) {
    ui.presentation.transfer = None;
    let Some(target) = ui.reader.target() else {
        return;
    };
    let selection = if let Some(selected) = tx.text_selection().filter(|s| !s.truncated()) {
        let mut texts = selected.texts().iter().filter(|t| t.is_selected());
        let Some(first) = texts.next() else {
            return;
        };
        let last = texts.next_back().unwrap_or(first);
        let mut ends = [(first, first.range().start), (last, last.range().end)];
        if selected.backward() {
            ends.reverse();
        }
        let rendered = ends.map(|(text, byte)| {
            let (_, path) = text.path().split_once("/file-rendered-scroll/")?;
            Some((path.to_owned(), byte))
        });
        if let [Some(anchor), Some(focus)] = rendered {
            TransferSelection::Rendered { anchor, focus }
        } else if ends.iter().all(|(t, _)| t.key() == Some(SOURCE)) {
            TransferSelection::Source {
                fold_generation: ui.document.folding(&target.path).generation(),
                anchor: ends[0].1,
                focus: ends[1].1,
            }
        } else {
            return;
        }
    } else if ui.document.editable()
        && (ui.document.edit().focused || ui.document.edit().has_any_selection())
        && !ui.presentation.search.query.focused
        && ui.document.folding(&target.path).projected.is_none()
    {
        TransferSelection::EditorFocus
    } else {
        return;
    };
    ui.presentation.transfer = Some(WindowTransfer {
        scope: ui.document.scope(),
        revision: ui.document.revision(),
        source: ui.presentation.source,
        selection,
    });
}

pub(in crate::files) fn restore(ui: &mut Ui, tx: &mut Tx) {
    let Some(transfer) = ui.presentation.transfer.take() else {
        return;
    };
    let Some(target) = ui.reader.target() else {
        return;
    };
    if ui.stopped
        || transfer.scope != ui.document.scope()
        || transfer.revision != ui.document.revision()
        || transfer.source != ui.presentation.source
    {
        return;
    }
    match transfer.selection {
        TransferSelection::EditorFocus => tx.focus("file-editor", false),
        TransferSelection::Source {
            fold_generation,
            anchor,
            focus,
        } => {
            if ui.document.folding(&target.path).generation() == fold_generation {
                tx.select_text_span(SOURCE, anchor, SOURCE, focus);
            }
        }
        TransferSelection::Rendered { anchor, focus } => {
            // Unkeyed Markdown runs need the destination window's full path.
            let detached = ui.detached;
            tx.read_elements(move |s: &mut State, elements, tx| {
                if !s.files.as_ref().is_some_and(|ui| {
                    ui.detached == detached
                        && !ui.presentation.source
                        && ui.document.scope() == transfer.scope
                        && ui.document.revision() == transfer.revision
                }) {
                    return;
                }
                if let Some(viewport) = elements
                    .iter()
                    .find(|item| !item.exiting && item.key.as_deref() == Some(RENDERED))
                {
                    let [from, to] =
                        [&anchor, &focus].map(|(path, _)| format!("{}/{path}", viewport.path));
                    tx.select_text_span(from, anchor.1, to, focus.1);
                }
            });
        }
    }
}
