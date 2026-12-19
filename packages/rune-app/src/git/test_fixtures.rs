use super::Ui;
use crate::State;

pub(crate) fn fixture_commit_preedit(s: &mut State, text: &str) {
    if let Some(ui) = &mut s.git.owner {
        ui.changes
            .draft
            .ime(&rune::edit::Ime::Preedit(text.to_owned(), None, Vec::new()));
    }
}

pub(crate) fn fixture_commit_draft(s: &mut State, text: Option<&str>) -> Option<String> {
    let ui = s.git.owner.as_mut()?;
    if let Some(text) = text {
        ui.changes.draft.replace_text(text);
    }
    Some(ui.changes.draft.text.clone())
}

pub(crate) fn fixture_open_picker(s: &mut State) {
    if s.git
        .owner
        .as_ref()
        .is_some_and(|ui| ui.inventory.is_none())
    {
        let shown = s.git.owner.as_ref().is_some_and(|ui| ui.shown);
        fixture_worktrees(s);
        if let Some(ui) = s.git.owner.as_mut() {
            ui.shown = shown;
        }
    }
    if let Some(ui) = s.git.owner.as_mut() {
        ui.online = true;
        ui.picker = true;
    }
}

pub(crate) fn fixture_worktrees(s: &mut State) {
    if let Some(ui) = s.git.owner.as_mut() {
        ui.online = true;
        ui.shown = true;
        ui.inventory = Some(codenomad_client::git::Worktrees {
            repository: codenomad_client::git::Repository::Git,
            default_directory: None,
            non_removable: Default::default(),
            trees: vec![
                codenomad_client::git::Worktree {
                    slug: "root".into(),
                    label: None,
                    directory: "D:/repo".into(),
                    service_directory: None,
                    branch: Some("main".into()),
                    head: None,
                    missing: false,
                },
                codenomad_client::git::Worktree {
                    slug: "review".into(),
                    label: None,
                    directory: "D:/repo-review".into(),
                    service_directory: None,
                    branch: Some("feature".into()),
                    head: None,
                    missing: false,
                },
            ],
        });
    }
}

pub(crate) fn fixture_online(s: &State) -> Option<bool> {
    s.git.owner.as_ref().map(|ui| ui.online)
}

pub(crate) fn fixture_unstaged_change(s: &mut State, path: &str) {
    if let Some(ui) = s.git.owner.as_mut() {
        ui.changes.replace(
            vec![codenomad_client::git::Status {
                path: path.into(),
                original_path: None,
                staged: None,
                unstaged: Some(codenomad_client::git::Change {
                    kind: "modified".into(),
                    additions: 1,
                    deletions: 0,
                }),
                whitespace_only: false,
            }],
            false,
        );
    }
}

pub(crate) fn fixture_open_placement_picker(s: &mut State) {
    if let Some(ui) = s.git.owner.as_mut() {
        ui.placement_picker = Some(vec![("review".into(), "review · feature".into())]);
    }
}

pub(crate) fn fixture_inventory(s: &mut State, worktrees: codenomad_client::git::Worktrees) {
    if let Some(ui) = &mut s.git.owner {
        ui.online = true;
        ui.inventory = Some(worktrees);
        ui.inventory_revision = ui.inventory_revision.wrapping_add(1);
    }
}

pub(crate) fn fixture_open_preview(s: &mut State) {
    let backend = crate::backend::Backend {
        client: codenomad_client::http::Http::new().unwrap(),
        base: "http://127.0.0.1:9/".into(),
        workspace: "test".into(),
        session: "s".into(),
        client_id: "c".into(),
        session_directory: None,
        fresh_mode: false,
    };
    let mut owner = Ui::new(
        backend,
        Some("/synthetic".into()),
        s.reads.clone(),
        s.wake.clone(),
    );
    owner.replace_preview(super::preview::Preview {
        source: super::preview::Source::Local(codenomad_client::git::Section::Unstaged),
        path: "diff.rs".into(),
        original_path: None,
    });
    s.git.owner = Some(owner);
}
