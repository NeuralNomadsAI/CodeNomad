use super::{document_action_tx, reader_view_width};
use crate::{
    State,
    files::{Ui, presentation::Kind},
    strings::t,
};
use rune::El;
use rune_theme_codenomad::document_reader as theme;

pub(super) fn is_find_shortcut(key: &rune::KeyEvent) -> bool {
    let is_f = match &key.key {
        rune::Key::Command(ch) => ch.eq_ignore_ascii_case(&'f'),
        rune::Key::Text(ch) => ch.eq_ignore_ascii_case("f"),
        _ => false,
    };
    let primary_alone = key.mods.primary()
        && !key.mods.alt
        && !key.mods.shift
        && !(cfg!(target_os = "macos") && key.mods.ctrl);
    is_f && primary_alone
}

fn scroll_to_match(ui: &Ui, offset: usize, wrap: bool, tx: &mut rune::Tx) {
    let text = &ui.document.edit().text;
    let source_layout = theme::editor::source_layout(text, wrap, reader_view_width(ui));
    let line_px = theme::source_font().line_px();
    let (x, y) = source_layout
        .offset_position(text, offset)
        .unwrap_or((0.0, 0.0));
    let scroll_x = if wrap { 0.0 } else { (x - 40.0).max(0.0) };
    let scroll_y = (y - 2.0 * line_px).max(0.0);
    let folded_source = ui
        .reader
        .target()
        .is_some_and(|target| ui.document.folding(&target.path).has_regions());
    let scroll_key = if ui.document.editable() || folded_source {
        ui.document
            .source_viewport()
            .prioritize_match([scroll_x, scroll_y]);
        format!("file-source-scroll-{}", ui.document.scope())
    } else {
        "file-source-scroll".to_owned()
    };
    tx.scroll_to_instant(&scroll_key, scroll_x, scroll_y);
}

pub(super) fn open_search(ui: &mut Ui, wrap: bool, tx: &mut rune::Tx) {
    if !matches!(ui.document_kind(), Some(Kind::Text(_))) {
        return;
    }
    if !ui.presentation.source {
        ui.presentation.rendered_scroll.retain_for_remount();
        ui.presentation.source = true;
        ui.pictures.suspend();
    }
    if let Some(target) = ui.reader.target() {
        // Restore the remembered projection first, then reveal all search results.
        drop(ui.document.folding(&target.path));
        ui.document.change_folding(None, false);
    }
    let revision = ui.document.revision();
    let offset = {
        let ui = &mut *ui;
        ui.presentation
            .search
            .open(&ui.document.edit().text, revision, tx);
        ui.presentation.search.active_offset()
    };
    if let Some(offset) = offset {
        scroll_to_match(ui, offset, wrap, tx);
    }
}

pub(super) fn bar(s: &State, ui: &Ui, scope: u64, wrap: bool) -> El {
    let count_label = if ui.presentation.search.query_empty() {
        String::new()
    } else if ui.presentation.search.count() == 0 {
        t("messageSection.search.count.none").to_owned()
    } else {
        let current = ui.presentation.search.active_index().unwrap_or(0) + 1;
        let total = ui.presentation.search.count();
        t("messageSection.search.count.matches")
            .replace("{current}", &current.to_string())
            .replace("{total}", &total.to_string())
    };
    let input_scope = s.input_scope.clone();
    let search_step = |delta: isize| {
        document_action_tx(s, move |ui, tx| {
            let revision = ui.document.revision();
            let offset = {
                let ui = &mut *ui;
                ui.presentation
                    .search
                    .step(&ui.document.edit().text, revision, delta)
            };
            if let Some(offset) = offset {
                scroll_to_match(ui, offset, wrap, tx);
            }
        })
    };
    theme::search_bar(
        &ui.presentation.search.query,
        t("messageSection.search.count.empty"),
        &count_label,
        ui.presentation.search.count() > 0,
        t("messageSection.search.previousAriaLabel"),
        t("messageSection.search.nextAriaLabel"),
        t("messageSection.search.closeAriaLabel"),
        t("sessionList.status.clear"),
        move |s: &mut State| -> &mut rune::TextEdit {
            if s.current_scope(&input_scope)
                && let Some(ui) = &mut s.files
                && ui.document.scope() == scope
            {
                return &mut ui.presentation.search.query;
            }
            *s.rejected_edit = rune::TextEdit::new("");
            &mut s.rejected_edit
        },
        document_action_tx(s, move |ui, tx| {
            let revision = ui.document.revision();
            let offset = {
                let ui = &mut *ui;
                ui.presentation
                    .search
                    .on_query_changed(&ui.document.edit().text, revision)
            };
            if let Some(offset) = offset {
                scroll_to_match(ui, offset, wrap, tx);
            }
        }),
        search_step(-1),
        search_step(1),
        document_action_tx(s, |ui, tx| ui.presentation.search.close(tx)),
    )
}
