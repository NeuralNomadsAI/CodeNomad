use super::{State, activate_enter, document_action_tx, layout, t, theme};
use crate::files::{Ui, document::editor::Decision};
use crate::settings::shortcuts;
use rune::{El, TextEdit};

pub(super) fn source(
    s: &State,
    ui: &Ui,
    path: &str,
    view_width: Option<f32>,
    highlights: Option<theme::SearchHighlights<'_>>,
    actions: &mut Vec<El>,
) -> Option<El> {
    if !ui.document.editable() {
        return None;
    }
    let dark = layout::dark();
    let wrap = crate::workspace::file_wrap(s);
    let scope = ui.document.scope();
    let disabled = !ui.document.writable();
    let save = |ui: &mut Ui, _: &mut rune::Tx| ui.save_document(ui.document.scope());
    let label = t("instanceShell.rightPanel.actions.save");
    let control = theme::editor::save(
        dark,
        label,
        &shortcuts::save_label(s),
        disabled,
        document_action_tx(s, save),
    )
    .key("file-save");
    actions.push(if disabled {
        control
    } else {
        activate_enter(control, document_action_tx(s, save))
    });

    let edit = ui.document.edit();
    let viewport = ui.document.source_viewport();
    let scroll_key = format!("file-source-scroll-{scope}");
    Some(theme::hold_source(
        &scroll_key,
        (
            std::rc::Rc::as_ptr(&s.input_scope),
            scope,
            path,
            edit,
            edit.affinity as u8,
            wrap,
            view_width.map(f32::to_bits),
            highlights.map(|h| (h.ranges, h.active)),
            viewport.reflow(),
        ),
        || editor(s, ui, path, &scroll_key, wrap, view_width, highlights),
    ))
}

fn editor(
    s: &State,
    ui: &Ui,
    path: &str,
    scroll_key: &str,
    wrap: bool,
    view_width: Option<f32>,
    highlights: Option<theme::SearchHighlights<'_>>,
) -> El {
    let dark = layout::dark();
    let scope = ui.document.scope();
    let input_scope = s.input_scope.clone();
    let field = theme::editor::field_with_highlights(
        dark,
        path,
        ui.document.edit(),
        path,
        wrap,
        view_width,
        highlights,
    )
    .on_edit(move |s: &mut State| -> &mut TextEdit {
        if s.current_scope(&input_scope)
            && let Some(ui) = &mut s.files
        {
            return ui.document.input(scope);
        }
        s.rejected_edit = TextEdit::new("");
        &mut s.rejected_edit
    })
    .on_change(document_action_tx(s, |ui, tx| {
        ui.document.changed(ui.document.scope());
        ui.presentation.copied_until = None;
        if ui.presentation.search.open {
            ui.presentation
                .search
                .sync(&ui.document.edit().text, ui.document.revision());
        }
        tx.wake_after(std::time::Duration::ZERO);
    }))
    .on_submit(document_action_tx(s, |ui, tx| {
        let scope = ui.document.scope();
        ui.document.input(scope).insert("\n");
        ui.document.changed(scope);
        ui.presentation.copied_until = None;
        if ui.presentation.search.open {
            ui.presentation
                .search
                .sync(&ui.document.edit().text, ui.document.revision());
        }
        tx.wake_after(std::time::Duration::ZERO);
    }))
    .on_key({
        let save = document_action_tx(s, |ui, _| ui.save_document(ui.document.scope()));
        let open_search = document_action_tx(s, move |ui, tx| super::open_search(ui, wrap, tx));
        move |s: &mut State, key, tx| {
            let composing = s
                .files
                .as_ref()
                .is_some_and(|ui| ui.document.edit().is_composing());
            if !composing && super::is_find_shortcut(key) {
                if !tx.key_repeat() {
                    open_search(s, tx);
                }
                return true;
            }
            if !composing && shortcuts::matches_save(s, key, tx) {
                if !tx.key_repeat() {
                    save(s, tx);
                }
                return true;
            }
            false
        }
    })
    .build(&theme::editor::code_kit(dark))
    .key("file-editor");
    let text = &ui.document.edit().text;
    let source_layout = theme::editor::SourceLayout::new(dark, text, wrap, view_width);
    let viewport = ui.document.source_viewport();
    let reflow = viewport.reflow();
    let restore = document_action_tx(s, {
        let viewport = viewport.clone();
        let scroll_key = scroll_key.to_owned();
        move |ui, tx| {
            if viewport.reflow() == reflow && (!wrap || view_width.is_some()) {
                viewport.restore(&scroll_key, &ui.document.edit().text, source_layout, tx);
            }
        }
    });
    // Replacement or a new wrap width can move rows without changing the viewport rectangle.
    let watch = rune::el()
        .key(format!(
            "{scroll_key}-anchor-{reflow}-{}",
            source_layout.width_key()
        ))
        .on_layout_tx(move |s, _, tx| restore(s, tx));
    theme::editor::editor_view(dark, field, text, wrap, view_width, watch)
        .key(scroll_key)
        .on_scroll_offset(move |scroll| viewport.observe(scroll.offset, source_layout))
}

pub(super) fn decision(s: &State, ui: &Ui) -> Option<El> {
    let prompt = ui.document.confirmation()?;
    let (message, cancel, confirm) = match prompt.decision {
        Decision::Overwrite => (
            "instanceShell.rightPanel.actions.conflict.message",
            "instanceShell.rightPanel.actions.conflict.cancelLabel",
            "instanceShell.rightPanel.actions.conflict.confirmLabel",
        ),
        Decision::Discard => (
            "instanceShell.rightPanel.actions.refreshDirty.message",
            "instanceShell.rightPanel.actions.refreshDirty.cancelLabel",
            "instanceShell.rightPanel.actions.refreshDirty.confirmLabel",
        ),
    };
    let scope = s.input_scope.clone();
    let document = ui.document.scope();
    Some(theme::editor::confirmation(
        layout::dark(),
        t(message),
        t(cancel),
        t(confirm),
        move |s: &mut State, accept, tx| {
            if s.current_scope(&scope)
                && let Some(ui) = &mut s.files
                && ui.document.scope() == document
            {
                ui.confirm_document(prompt.id, accept);
                tx.wake_after(std::time::Duration::ZERO);
            }
        },
    ))
}
