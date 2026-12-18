use super::*;
use codenomad_client::git::{Change, Status};

mod changes_and_selection;
mod localization;
mod mutations_and_history;
mod preview_and_reading;
mod refresh_and_invalidation;
mod worktrees_and_placement;

fn change(path: impl Into<String>, staged: bool, whitespace: bool, score: u64) -> Status {
    let counts = Change {
        kind: "modified".into(),
        additions: score,
        deletions: 1,
    };
    Status {
        path: path.into(),
        original_path: None,
        whitespace_only: whitespace,
        staged: staged.then(|| counts.clone()),
        unstaged: Some(counts),
    }
}

fn statuses(ui: &mut Ui, rows: Vec<Status>) {
    ui.accept(Lane::Changes, Value::Changes(rows, None, ui.index_revision));
}

fn ui() -> Ui {
    let backend = Backend {
        base: "http://127.0.0.1:1/".into(),
        workspace: "workspace".into(),
        session: "session".into(),
        client: codenomad_client::http::Http::new().unwrap(),
        client_id: "test".into(),
        session_directory: None,
        fresh_mode: false,
    };
    let mut ui = Ui::new(
        backend,
        Some("D:/repo".into()),
        Reads::default(),
        std::sync::Arc::new(|| {}),
    );
    ui.accept(
        Lane::Worktrees,
        Value::Worktrees(Worktrees {
            repository: Repository::Git,
            default_directory: None,
            non_removable: Default::default(),
            trees: vec![
                Worktree {
                    slug: "root".into(),
                    label: None,
                    directory: "D:/repo".into(),
                    branch: Some("main".into()),
                    head: Some("a".repeat(40)),
                    service_directory: Some("/mnt/d/repo".into()),
                    missing: false,
                },
                Worktree {
                    slug: "other".into(),
                    label: None,
                    directory: "D:/other".into(),
                    branch: None,
                    head: None,
                    service_directory: None,
                    missing: false,
                },
            ],
        }),
    );
    ui
}
