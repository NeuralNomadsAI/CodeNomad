//! TextEdit lives in the document. Rune's selectable text belongs to the window;
//! `select_text` can restore one node, not a selection spanning Markdown blocks.
use crate::{
    State,
    files::{
        Ui,
        presentation::{TransferSelection, WindowTransfer},
    },
};
use rune::Tx;

const RENDERED: &str = "file-rendered-scroll";

pub(in crate::files) fn capture(ui: &mut Ui, tx: &Tx) {
    ui.presentation.transfer = None;
    let Some(target) = ui.reader.target() else {
        return;
    };
    let selection = if let Some(selected) = tx.text_selection().filter(|s| !s.truncated()) {
        let mut texts = selected.texts().iter().filter(|t| t.is_selected());
        let (Some(text), None) = (texts.next(), texts.next()) else {
            return;
        };
        if let Some((_, suffix)) = text.path().split_once("/file-rendered-scroll/") {
            TransferSelection::Rendered {
                relative_path: suffix.to_owned(),
                range: text.range(),
            }
        } else if text.key() == Some("file-source-text") {
            TransferSelection::Source {
                fold_generation: ui.document.folding(&target.path).generation(),
                range: text.range(),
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
            range,
        } => {
            if ui.document.folding(&target.path).generation() == fold_generation {
                tx.select_text("file-source-text", range);
            }
        }
        TransferSelection::Rendered {
            relative_path,
            range,
        } => {
            // Unkeyed Markdown runs need the destination window's full path.
            let detached = ui.detached;
            tx.read_layout(RENDERED, move |s: &mut State, rect, tx| {
                let Some([x, y, w, h]) = rect else { return };
                let owner = s.input_scope.clone();
                tx.elements_at_in_with(
                    RENDERED,
                    x + w * 0.5,
                    y + h * 0.5,
                    rune::Pick::new().transparent(true),
                    move |s: &mut State, hits, tx| {
                        if !s.current_scope(&owner)
                            || !s.files.as_ref().is_some_and(|ui| {
                                ui.detached == detached
                                    && !ui.presentation.source
                                    && ui.document.scope() == transfer.scope
                                    && ui.document.revision() == transfer.revision
                            })
                        {
                            return;
                        }
                        if let Some(viewport) =
                            hits.iter().find(|item| item.key() == Some(RENDERED))
                        {
                            tx.select_text(format!("{}/{relative_path}", viewport.path()), range);
                        }
                    },
                );
            });
        }
    }
}
