use super::*;
use rune_theme_codenomad::search_field::{FieldSize, SearchField};

pub(super) fn view(s: &State, ui: &Ui, scroll_panel: bool) -> El {
    let name = t("gitPanel.filter");
    let filter_input = SearchField::boxed(
        layout::hinted_field(&ui.filter, name)
            .label(name)
            .input_mode(rune::InputMode::Search)
            .autofill(rune::Autofill::Off)
            .on_edit(edit(s, |ui| &mut ui.filter)),
        "git-filter",
    )
    .field_size(FieldSize::Compact)
    .clear_button(
        !ui.filter.text.is_empty(),
        t("sessionList.status.clear"),
        handler(s, |ui, tx| {
            ui.filter = rune::TextEdit::new("");
            tx.focus("git-filter", tx.focus_visible());
        }),
    )
    .build();
    let filter_bar = theme::filter_bar(filter_input).key("git-filter-bar");
    let mut body =
        files_panel::saved_scroll::<State>("git-history-list", &ui.history_scroll, scroll_panel);
    let filter = (!ui.filter.text.is_empty()).then(|| ui.filter.text.to_lowercase());
    let has_commits = ui
        .history
        .page
        .as_ref()
        .is_some_and(|page| !page.commits.is_empty());
    let dates = ui.history.dates(locale());
    let matches = ui
        .history
        .page
        .iter()
        .flat_map(|page| &page.commits)
        .zip(dates.iter())
        .filter(|(commit, _)| match &filter {
            None => true,
            Some(filter) => format!("{} {} {}", commit.subject, commit.author, commit.id)
                .to_lowercase()
                .contains(filter),
        });
    let mut empty = true;
    for (commit, date) in matches {
        empty = false;
        let id = commit.id.clone();
        let subject = commit.subject.clone();
        let refs = commit.refs.clone();
        let author = format!("{} · {date}", commit.author);
        let short = id.chars().take(7).collect::<String>();
        let key = format!("git-commit-{id}");
        let mut name = format!("{subject} · {author} · {short}");
        let mut content = col()
            .full_width()
            .separate(Space::Xs)
            .child(theme::history_subject(subject));
        if !refs.is_empty() {
            name.push_str(" · ");
            name.push_str(&refs);
            let tooltip = refs.clone();
            content = content.child(theme::history_refs(refs).literal_direction().help(tooltip));
        }
        let content = content.child(theme::history_meta(author, short));
        body = body.child(
            theme::history_row(
                name,
                content,
                !ui.online,
                run(s, move |s, tx| {
                    if let Some(ui) = &mut s.git.owner {
                        ui.select_commit(id.clone());
                        tx.focus("git-history-back", tx.focus_visible());
                    }
                }),
            )
            .key(key),
        );
    }
    if empty && !ui.loading() {
        let empty_key = if filter.is_some() && has_commits {
            "gitPanel.noMatchingCommits"
        } else {
            "gitPanel.emptyHistory"
        };
        body = body.child(theme::note(t(empty_key), "status").key("git-history-empty"));
    }
    if ui.history.page.as_ref().is_some_and(|page| page.has_more) {
        body = body.child(
            theme::panel_more_button(
                t("gitPanel.more"),
                None,
                ui.loading() || !ui.online,
                handler(s, |ui, _| ui.more()),
            )
            .key("git-history-more"),
        );
    }
    if ui.loading() {
        body =
            body.child(theme::note(t("instanceInfo.loading"), "status").key("git-history-loading"));
    }
    files_panel::body_column(scroll_panel)
        .child(filter_bar)
        .child(files_panel::viewport(body, scroll_panel))
}
