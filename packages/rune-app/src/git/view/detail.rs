use super::{
    El, Preview, State, Ui, action, file_count, files_panel, handler, preview_button, t, theme,
};
use crate::git::Source;

pub(super) fn view(s: &State, ui: &Ui, scroll_panel: bool) -> El {
    let mut body =
        files_panel::saved_scroll::<State>("git-history-detail", &ui.detail_scroll, scroll_panel)
            .child(
                theme::history_back(
                    t("filesPanel.commits"),
                    handler(s, |ui, tx| {
                        let id = ui.history.selected.clone();
                        ui.back_to_history();
                        if let Some(id) = id {
                            tx.focus(format!("git-commit-{id}"), tx.focus_visible());
                        }
                    }),
                )
                .key("git-history-back"),
            );
    if let Some(details) = &ui.history.details {
        body = body.child(
            theme::history_summary(
                &details.id,
                &details.message,
                file_count(details.files.len()),
            )
            .key("git-commit-summary"),
        );
        let subject = details
            .message
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned();
        let mut files = theme::file_listbox(t("filesPanel.commits"), false);
        for file in &details.files {
            let target = Preview {
                source: Source::Commit {
                    id: details.id.clone(),
                    subject: subject.clone(),
                },
                path: file.path.clone(),
                original_path: file.original_path.clone(),
            };
            let active = ui.preview.as_ref() == Some(&target);
            let selected = ui.history.file.as_ref() == Some(&file.path);
            let path = file.path.clone();
            let hover = file
                .original_path
                .as_ref()
                .map_or_else(|| path.clone(), |old| format!("{old} → {path}"));
            let main = theme::file_item(
                path.clone(),
                file.kind.clone(),
                true,
                None,
                hover,
                false,
                selected,
                false,
                action(s, move |s, _: rune::Mods, _| {
                    if let Some(ui) = &mut s.git.owner {
                        ui.history.file = Some(path.clone());
                    }
                }),
            )
            .key(format!("git-commit-file-item-{}", file.path));
            files = files.child(
                theme::file_row(selected)
                    .key(format!("git-commit-file-{}", file.path))
                    .child(main)
                    .child(
                        theme::file_row_actions(super::reveal_row_actions_at_rest(s) || active)
                            .key(format!("git-commit-file-actions-{}", file.path))
                            .child(preview_button(
                                s,
                                &format!("git-commit-file-preview-{}", file.path),
                                target,
                                ui.backend.session.is_empty(),
                                active,
                            )),
                    ),
            );
        }
        if !details.files.is_empty() {
            body = body.child(files);
        }
    }
    if ui.loading() {
        body =
            body.child(theme::note(t("instanceInfo.loading"), "status").key("git-detail-loading"));
    }
    files_panel::viewport(body, scroll_panel)
}
