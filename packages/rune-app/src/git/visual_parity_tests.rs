use super::*;
use crate::{State, strings};
use codenomad_client::git::{
    Change, Commit, CommitFile, Details, Diff, GitError, Page, Repository, Section, Status,
    Worktree, Worktrees,
};
use rune::{Cx, El, Env, Runtime};
use rune_theme_codenomad::{document_reader, field_kit, kit};
use serde_json::Value as Json;

fn render_panel(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("en", || {
        crate::settings::render(s, cx, |_| super::view::panel(s, 360.0, rune::el()))
    })
}

fn render_reader(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("en", || {
        crate::settings::render(s, cx, |_| super::view::reader(s))
    })
}

fn render_reader_rtl(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("he", || {
        crate::settings::render(s, cx, |_| super::view::reader(s))
    })
}

fn render_document_header_ref(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("en", || {
        crate::settings::render(s, cx, |_| {
            document_reader::header("ref", "", None, vec![], None).key("ref-doc-header")
        })
    })
}

fn document_header_ref_rt(dark: bool) -> Runtime<State> {
    let mut rt = Runtime::new(
        crate::init(),
        render_document_header_ref,
        (640.0, 120.0),
        Env::new(dark, 1.0),
    );
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing key {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn has_state(node: &Json, state: &str) -> bool {
    node["states"]
        .as_array()
        .is_some_and(|states| states.iter().any(|entry| entry.as_str() == Some(state)))
}

fn find_node<'a>(value: &'a Json, key: &str) -> Option<&'a Json> {
    if value.get("key").and_then(Json::as_str) == Some(key) {
        return Some(value);
    }
    if let Some(children) = value.get("children").and_then(Json::as_array) {
        for child in children {
            if let Some(found) = find_node(child, key) {
                return Some(found);
            }
        }
    }
    None
}

fn sample_ui(repository: Repository) -> Ui {
    let backend = Backend {
        base: "http://127.0.0.1:9/".into(),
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
    ui.online = true;
    ui.shown = true;
    ui.accept(Lane::Preferences, Value::Preferences(true));
    ui.accept(
        Lane::Worktrees,
        Value::Worktrees(Worktrees {
            repository,
            default_directory: None,
            non_removable: Default::default(),
            trees: vec![
                Worktree {
                    slug: "root".into(),
                    label: None,
                    directory: "D:/repo".into(),
                    service_directory: None,
                    branch: (repository == Repository::Git).then(|| "feat/git-panel-parity".into()),
                    head: Some("abcdef123456".into()),
                    missing: false,
                },
                Worktree {
                    slug: "review".into(),
                    label: None,
                    directory: "D:/repo/.codenomad/worktrees/review".into(),
                    service_directory: None,
                    branch: (repository == Repository::Git).then(|| "review/branch".into()),
                    head: Some("123456abcdef".into()),
                    missing: false,
                },
            ],
        }),
    );
    ui
}

fn status_row(path: &str, staged: Option<&str>, unstaged: Option<&str>) -> Status {
    let mk = |kind: &str, add: u64, del: u64| Change {
        kind: kind.into(),
        additions: add,
        deletions: del,
    };
    Status {
        path: path.into(),
        original_path: None,
        staged: staged.map(|k| mk(k, 4, 1)),
        unstaged: unstaged.map(|k| mk(k, 2, 3)),
        whitespace_only: false,
    }
}

#[test]
fn git_header_modes_worktrees_and_uninitialized_states_match_solid_in_light_and_dark() {
    for dark in [false, true] {
        let mut s = crate::init();
        let mut owner = sample_ui(Repository::Git);
        owner.mode = Mode::Changes;
        owner.accept(
            Lane::Changes,
            Value::Changes(
                vec![status_row("src/lib.rs", Some("modified"), None)],
                None,
                owner.index_revision,
            ),
        );
        s.git.owner = Some(owner);

        let mut rt = Runtime::new(s, render_panel, (360.0, 640.0), Env::new(dark, 1.0));
        settle(&mut rt);

        let elements = rt.elements();
        let panel = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("git-panel"))
            .expect("git-panel");
        assert_eq!(panel.fill, kit(dark).c.layer_01);
        assert!(
            elements
                .iter()
                .any(|el| el.help.as_deref() == Some("feat/git-panel-parity")),
            "branch title must carry hover tooltip in dark={dark}"
        );
        assert!(
            elements
                .iter()
                .any(|el| el.key.as_deref() == Some("git-refresh"))
        );
        assert!(
            elements
                .iter()
                .any(|el| el.key.as_deref() == Some("git-mode"))
        );
        assert!(
            elements
                .iter()
                .any(|el| el.key.as_deref() == Some("git-count"))
        );

        let tree = rt.accessibility_json();
        let mode_group = find_node(&tree, "git-mode").expect("git-mode switch");
        assert_eq!(mode_group["role"], "radio-group");
        let worktree = find_node(&tree, "git-worktree-trigger").expect("git-worktree picker");
        assert_eq!(worktree["description"], "D:/repo");

        // Uninitialized repository: suppresses stale Changes lane errors and offers Initialize Git.
        let mut uninit = crate::init();
        let mut owner = sample_ui(Repository::Uninitialized);
        owner.mode = Mode::Changes;
        owner.read_failed(Lane::Changes, GitError::UnexpectedResponse.into());
        uninit.git.owner = Some(owner);
        let mut rt = Runtime::new(uninit, render_panel, (360.0, 640.0), Env::new(dark, 1.0));
        settle(&mut rt);
        let tree = rt.accessibility_json();
        assert!(find_node(&tree, "git-error-changes").is_none());
        let note = find_node(&tree, "git-init-note").expect("git-init-note");
        assert_eq!(note["role"], "status");
        assert!(find_node(&tree, "git-init").is_some());

        // No-Git directory mode: branch falls back to folder basename and surfaces lane alert.
        let mut no_git = crate::init();
        let mut owner = sample_ui(Repository::NoGit);
        owner.mode = Mode::Changes;
        owner.read_failed(Lane::Changes, GitError::CheckoutUnavailable.into());
        no_git.git.owner = Some(owner);
        let mut rt = Runtime::new(no_git, render_panel, (360.0, 640.0), Env::new(dark, 1.0));
        settle(&mut rt);
        let elements = rt.elements();
        assert!(
            elements.iter().any(|el| el.help.as_deref() == Some("repo")),
            "NoGit branch label must fall back to folder basename"
        );
        let tree = rt.accessibility_json();
        let alert = find_node(&tree, "git-error-changes").expect("NoGit changes alert");
        assert_eq!(alert["role"], "alert");
        assert!(find_node(&tree, "git-section-staged").is_some());
        assert!(find_node(&tree, "git-commit-box").is_some());
        assert!(find_node(&tree, "git-section-unstaged").is_some());

        // Read failure before inventory arrives keeps Changes/Commits structure and no-session notice (E1).
        let mut failed = crate::init();
        let mut owner = sample_ui(Repository::Git);
        owner.inventory = None;
        owner.backend.session.clear();
        owner.mode = Mode::Changes;
        owner.read_failed(Lane::Worktrees, GitError::UnexpectedResponse.into());
        failed.git.owner = Some(owner);
        let mut rt = Runtime::new(failed, render_panel, (360.0, 640.0), Env::new(dark, 1.0));
        settle(&mut rt);
        let tree = rt.accessibility_json();
        assert!(find_node(&tree, "git-error-worktrees").is_some());
        assert!(find_node(&tree, "git-no-session").is_some());
        assert!(find_node(&tree, "git-section-staged").is_some());
        assert!(find_node(&tree, "git-commit-message").is_some());
        assert!(find_node(&tree, "git-commit").is_some());
        assert!(find_node(&tree, "git-section-unstaged").is_some());
        rt.update(|s, _| {
            let ui = s.git.owner.as_mut().unwrap();
            ui.mode = Mode::History;
            ui.read_failed(Lane::History, GitError::UnexpectedResponse.into());
        });
        settle(&mut rt);
        let tree = rt.accessibility_json();
        assert!(find_node(&tree, "git-error-history").is_some());
        assert!(find_node(&tree, "git-no-session").is_some());
        assert!(find_node(&tree, "git-filter").is_some());
        assert!(find_node(&tree, "git-history-empty").is_some());
    }
}

#[test]
fn git_changes_sections_commit_box_and_notices_match_solid_in_light_and_dark() {
    for dark in [false, true] {
        let mut s = crate::init();
        let mut owner = sample_ui(Repository::Git);
        owner.mode = Mode::Changes;
        let rows = vec![
            status_row("src/staged.rs", Some("added"), None),
            status_row("src/modified.rs", None, Some("modified")),
            status_row("src/untracked.rs", None, Some("untracked")),
        ];
        owner.accept(
            Lane::Changes,
            Value::Changes(rows, None, owner.index_revision),
        );
        owner.changes.draft = TextEdit::new("feat: align git panel");
        owner.changes.bulk.insert(changes::Id {
            section: Section::Staged,
            path: "src/staged.rs".into(),
        });
        owner.changes.bulk.insert(changes::Id {
            section: Section::Unstaged,
            path: "src/modified.rs".into(),
        });
        let preview_target = Preview {
            source: Source::Local(Section::Staged),
            path: "src/staged.rs".into(),
            original_path: None,
        };
        owner.replace_preview(preview_target);
        s.git.owner = Some(owner);

        let mut rt = Runtime::new(s, render_panel, (420.0, 720.0), Env::new(dark, 1.0));
        settle(&mut rt);

        let elements = rt.elements();
        let commit_input = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("git-commit-message"))
            .expect("git-commit-message");
        assert_eq!(
            commit_input.fill,
            field_kit(dark).c.bg_base,
            "commit textarea must use --surface-field in dark={dark}"
        );
        let ref_rt = document_header_ref_rt(dark);
        let ref_els = ref_rt.elements();
        let ref_doc_header = ref_els
            .iter()
            .find(|el| el.key.as_deref() == Some("ref-doc-header"))
            .expect("ref-doc-header");
        let staged_group = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("staged"))
            .expect("staged section group");
        let unstaged_group = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("unstaged"))
            .expect("unstaged section group");
        assert_eq!(
            staged_group.border_color, ref_doc_header.border_color,
            "non-last section must draw --border-divider bottom border in dark={dark}"
        );
        assert_eq!(
            unstaged_group.border_color, None,
            "last section must omit bottom border matching Solid last:border-b-0 in dark={dark}"
        );
        let staged_section = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("git-section-staged"))
            .expect("staged section header");
        let unstaged_section = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("git-section-unstaged"))
            .expect("unstaged section header");
        assert!(staged_section.rect[1] < unstaged_section.rect[1]);
        let commit_box = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("git-commit-box"))
            .expect("git-commit-box");
        // Single-file selection in each section renders its full-width stage/unstage
        // action bar (`Stage file · <path>` / `Unstage file · <path>`) in its own section,
        // without trailing discard buttons.
        for bulk_key in ["git-bulk-staged", "git-bulk-unstaged"] {
            assert!(
                elements
                    .iter()
                    .any(|el| el.key.as_deref() == Some(bulk_key)),
                "single-row selection must render {bulk_key} in dark={dark}"
            );
        }
        let bulk_unstaged = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("git-bulk-unstaged"))
            .expect("git-bulk-unstaged");
        assert!(
            bulk_unstaged.rect[1] > unstaged_section.rect[1],
            "git-bulk-unstaged must mount inside the Unstaged section in dark={dark}"
        );
        assert!(
            elements
                .iter()
                .any(|el| el.key.as_deref() == Some("git-stage-action-path")),
            "single-row selection must render literal-direction path element in dark={dark}"
        );
        for absent_key in ["git-bulk-discard-staged", "git-bulk-discard-unstaged"] {
            assert!(
                elements
                    .iter()
                    .all(|el| el.key.as_deref() != Some(absent_key)),
                "must not render {absent_key} in dark={dark}"
            );
        }

        // Collapsing Staged must keep git-bulk-unstaged visible in Unstaged.
        rt.update(|s, _| {
            s.git.owner.as_mut().unwrap().changes.open[0] = false;
        });
        settle(&mut rt);
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("git-bulk-unstaged")),
            "git-bulk-unstaged must stay visible when Staged is collapsed in dark={dark}"
        );
        rt.update(|s, _| {
            s.git.owner.as_mut().unwrap().changes.open[0] = true;
        });
        settle(&mut rt);

        // Selecting 2+ rows in a section mounts the full-width multi-selection bulk bar
        // with secondary muted ink and no trailing discard button.
        rt.update(|s, _| {
            let owner = s.git.owner.as_mut().unwrap();
            owner.changes.bulk.insert(changes::Id {
                section: Section::Unstaged,
                path: "src/untracked.rs".into(),
            });
        });
        settle(&mut rt);
        let elements = rt.elements();
        let expected_inner_w = commit_box.rect[2] - 16.0;
        let bulk = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("git-bulk-unstaged"))
            .expect("missing git-bulk-unstaged for multi-selection");
        assert!(
            (bulk.rect[2] - expected_inner_w).abs() <= 2.0,
            "git-bulk-unstaged must stand alone across full commit-box inner width ({expected_inner_w}), got {}",
            bulk.rect[2]
        );
        assert!(
            bulk.fill.a == 0.0,
            "git-bulk-unstaged must render without dark framed background in dark={dark}"
        );
        assert_eq!(
            bulk.border_color, None,
            "git-bulk-unstaged must render without border frame in dark={dark}"
        );
        assert!(
            elements.iter().all(|el| {
                !matches!(
                    el.key.as_deref(),
                    Some("git-bulk-discard-staged" | "git-bulk-discard-unstaged")
                )
            }),
            "bulk bar has no trailing discard button"
        );
        let secondary_ink = kit(dark).c.text_muted;
        let accent_ink = kit(dark).c.text_accent;
        assert!(
            elements.iter().any(|el| {
                el.key.as_deref() == Some("git-stage-action-verb")
                    && el.text_color == Some(secondary_ink)
                    && el.text_color != Some(accent_ink)
            }),
            "multi-selection bulk verb must use secondary muted ink in dark={dark}"
        );

        let tree = rt.accessibility_json();
        assert!(find_node(&tree, "git-commit-box").is_some());
        let commit_btn = find_node(&tree, "git-commit").expect("git-commit button");
        assert!(!has_state(commit_btn, "disabled"));
        let staged_preview =
            find_node(&tree, "git-row-staged:preview:src/staged.rs").expect("staged eye button");
        assert!(has_state(staged_preview, "checked"));

        // Empty changes + missing session notices carry clean status roles.
        let mut empty = crate::init();
        let mut owner = sample_ui(Repository::Git);
        owner.backend.session.clear();
        owner.mode = Mode::Changes;
        owner.accept(
            Lane::Changes,
            Value::Changes(vec![], None, owner.index_revision),
        );
        empty.git.owner = Some(owner);
        let mut rt = Runtime::new(empty, render_panel, (360.0, 640.0), Env::new(dark, 1.0));
        settle(&mut rt);
        let tree = rt.accessibility_json();
        let empty_note = find_node(&tree, "git-changes-empty").expect("empty changes note");
        assert_eq!(empty_note["role"], "status");
        let no_session = find_node(&tree, "git-no-session").expect("no-session note");
        assert_eq!(no_session["role"], "status");
    }
}

#[test]
fn git_history_and_commit_detail_views_match_solid_in_light_and_dark() {
    let refs = "HEAD -> feat/git-panel-parity, origin/feat/rust-server";
    for dark in [false, true] {
        let mut s = crate::init();
        let mut owner = sample_ui(Repository::Git);
        owner.mode = Mode::History;
        owner.accept(
            Lane::History,
            Value::History(
                Page {
                    head: Some("abcdef1234567890".into()),
                    commits: vec![Commit {
                        id: "abcdef1234567890".into(),
                        subject: "feat(git): align history panel".into(),
                        author: "Ada Lovelace".into(),
                        date: "2026-11-28T10:00:00Z".into(),
                        refs: refs.into(),
                    }],
                    has_more: true,
                },
                false,
            ),
        );
        s.git.owner = Some(owner);

        let mut rt = Runtime::new(s, render_panel, (380.0, 640.0), Env::new(dark, 1.0));
        settle(&mut rt);

        let elements = rt.elements();
        let filter_bar = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("git-filter-bar"))
            .expect("git-filter-bar");
        let history_list = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("git-history-list"))
            .expect("git-history-list");
        assert!(
            !filter_bar.path.starts_with(&history_list.path),
            "git-filter-bar must stay pinned above git-history-list in dark={dark}"
        );
        let filter = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("git-filter"))
            .expect("git-filter");
        assert_eq!(filter.fill, field_kit(dark).c.bg_base);
        assert!(
            elements.iter().any(|el| el.help.as_deref() == Some(refs)),
            "commit refs must expose full hover tooltip in dark={dark}"
        );
        let more = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("git-history-more"))
            .expect("git-history-more");
        assert!(more.rect[2] > 200.0, "more button should span full width");

        let tree = rt.accessibility_json();
        let commit_row = find_node(&tree, "git-commit-abcdef1234567890").expect("commit row node");
        let row_name = commit_row["name"].as_str().unwrap_or_default();
        assert!(
            row_name.contains("abcdef1"),
            "short 7-char hash expected in {row_name}"
        );
        assert!(row_name.contains("Ada Lovelace"));
        assert!(
            row_name.contains(refs),
            "commit refs {refs:?} missing from accessible name {row_name:?} in dark={dark}"
        );

        // Non-matching filter shows a filter-specific empty notice with status role.
        rt.update(|s, _| {
            s.git.owner.as_mut().unwrap().filter = TextEdit::new("zzzz-no-match");
        });
        settle(&mut rt);
        let tree = rt.accessibility_json();
        let empty_history = find_node(&tree, "git-history-empty").expect("empty filter notice");
        assert_eq!(empty_history["role"], "status");
        let no_match_text = strings::with_locale("en", || strings::t("gitPanel.noMatchingCommits"));
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.text.as_deref() == Some(no_match_text)),
            "active filter with 0 matches must show noMatchingCommits in dark={dark}"
        );

        // Commit detail shows back button, summary, and file rows with preview eye toggle.
        rt.update(|s, _| {
            let owner = s.git.owner.as_mut().unwrap();
            owner.filter = TextEdit::new("");
            owner.history.selected = Some("abcdef1234567890".into());
            owner.accept(
                Lane::Details,
                Value::Details(Details {
                    id: "abcdef1234567890".into(),
                    message: "feat(git): align history panel\n\nBody line".into(),
                    files: vec![CommitFile {
                        path: "packages/rune-app/src/git/view.rs".into(),
                        original_path: Some("packages/rune-app/src/git/old.rs".into()),
                        kind: "R".into(),
                    }],
                }),
            );
        });
        settle(&mut rt);
        let tree = rt.accessibility_json();
        assert!(find_node(&tree, "git-history-back").is_some());
        assert!(find_node(&tree, "git-commit-summary").is_some());
        assert!(
            find_node(
                &tree,
                "git-commit-file-item-packages/rune-app/src/git/view.rs"
            )
            .is_some()
        );
        assert!(
            find_node(
                &tree,
                "git-commit-file-preview-packages/rune-app/src/git/view.rs"
            )
            .is_some()
        );
        let elements = rt.elements();
        assert!(
            elements.iter().any(|el| {
                el.help.as_deref()
                    == Some("packages/rune-app/src/git/old.rs → packages/rune-app/src/git/view.rs")
            }),
            "renamed commit file must carry old -> new tooltip"
        );
    }
}

#[test]
fn git_diff_reader_toolbar_surfaces_notices_and_rtl_match_solid_in_light_and_dark() {
    for dark in [false, true] {
        let mut s = crate::init();
        let mut owner = sample_ui(Repository::Git);
        owner.mode = Mode::Changes;
        owner.replace_preview(Preview {
            source: Source::Local(Section::Unstaged),
            path: "src/app.rs".into(),
            original_path: None,
        });
        owner.accept(
            Lane::Preview,
            Value::Preview(Diff::Text {
                before: "fn main() {\n    println!(\"hi\");\n}\n".into(),
                after: "fn main() {\n    println!(\"hi\");   \n}\n".into(),
            }),
        );
        s.git.owner = Some(owner);

        let mut rt = Runtime::new(s, render_reader, (720.0, 520.0), Env::new(dark, 1.0));
        settle(&mut rt);

        let ref_rt = document_header_ref_rt(dark);
        let ref_els = ref_rt.elements();
        let ref_doc_header = ref_els
            .iter()
            .find(|el| el.key.as_deref() == Some("ref-doc-header"))
            .expect("ref-doc-header");
        let k = kit(dark);
        let elements = rt.elements();
        let reader = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("git-reader-1"))
            .expect("git-reader");
        let header = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("git-diff-header"))
            .expect("git-diff-header");
        let mode_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("git-diff-mode"))
            .expect("git-diff-mode");
        let context_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("git-diff-context"))
            .expect("git-diff-context");
        let wrap_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("git-diff-wrap"))
            .expect("git-diff-wrap");
        let close_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("git-diff-close"))
            .expect("git-diff-close");
        let notice_el = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("git-diff-notice"))
            .expect("git-diff-notice element");

        assert_eq!(
            reader.fill, k.c.page,
            "diff reader must use --surface-canvas"
        );
        assert_eq!(
            header.fill, ref_doc_header.fill,
            "diff header must match document_reader --surface-chrome"
        );
        assert_eq!(
            header.border_color, ref_doc_header.border_color,
            "diff header must match document_reader --border-divider"
        );
        assert_eq!(
            notice_el.text_color,
            Some(k.c.text_muted),
            "diff notice must use --text-secondary"
        );
        assert_eq!(
            notice_el.border_color,
            Some(k.c.border_base),
            "diff notice must use --border-base"
        );
        assert!(
            mode_btn.rect[0] < context_btn.rect[0]
                && context_btn.rect[0] < wrap_btn.rect[0]
                && wrap_btn.rect[0] < close_btn.rect[0],
            "DiffToolbar + wrap + close order must match Solid in LTR"
        );
        assert!(
            (close_btn.rect[1] - mode_btn.rect[1]).abs() < 12.0,
            "close button must sit on the existing top toolbar row"
        );
        assert!(
            elements.iter().all(|el| {
                !el.text
                    .as_deref()
                    .is_some_and(|txt| txt.starts_with("root · "))
            }),
            "diff subtitle must not expose raw root slug"
        );
        assert!(
            elements.iter().any(|el| {
                el.text
                    .as_deref()
                    .is_some_and(|txt| txt.starts_with("Workspace · "))
            }),
            "diff subtitle must use localized workspace label for root checkout"
        );

        let tree = rt.accessibility_json();
        let notice = find_node(&tree, "git-diff-notice").expect("whitespace-only notice");
        assert_eq!(notice["role"], "status");
        assert!(!has_state(
            find_node(&tree, "git-diff-wrap").unwrap(),
            "disabled"
        ));

        // Toggling split & full context updates button checked states.
        click(&mut rt, "git-diff-mode");
        click(&mut rt, "git-diff-context");
        let tree = rt.accessibility_json();
        assert!(has_state(
            find_node(&tree, "git-diff-mode").unwrap(),
            "checked"
        ));
        assert!(has_state(
            find_node(&tree, "git-diff-context").unwrap(),
            "checked"
        ));
        assert!(has_state(
            find_node(&tree, "git-diff-wrap").unwrap(),
            "disabled"
        ));
        let split_wrap_help = strings::with_locale("en", || {
            strings::t("instanceShell.diff.wordWrapSplitUnavailable")
        });
        let split_wrap_el = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("git-diff-wrap"))
            .expect("split git-diff-wrap");
        assert_eq!(split_wrap_el.help.as_deref(), Some(split_wrap_help));
        let wrap = super::diff_preferences(&rt.state).wrap;
        click(&mut rt, "git-diff-wrap");
        assert_eq!(super::diff_preferences(&rt.state).wrap, wrap);

        // Image diff hides context & wrap buttons while keeping mode and close.
        rt.update(|s, _| {
            s.git.owner.as_mut().unwrap().accept(
                Lane::Preview,
                Value::Preview(Diff::Image {
                    mime: "image/png".into(),
                    before: None,
                    after: None,
                }),
            );
        });
        settle(&mut rt);
        let tree = rt.accessibility_json();
        assert!(find_node(&tree, "git-diff-mode").is_some());
        assert!(find_node(&tree, "git-diff-close").is_some());
        assert!(find_node(&tree, "git-diff-context").is_none());
        assert!(find_node(&tree, "git-diff-wrap").is_none());

        // Binary diff renders clean binary status notice.
        rt.update(|s, _| {
            s.git
                .owner
                .as_mut()
                .unwrap()
                .accept(Lane::Preview, Value::Preview(Diff::Binary));
        });
        settle(&mut rt);
        let tree = rt.accessibility_json();
        let binary = find_node(&tree, "git-diff-binary").expect("binary notice");
        assert_eq!(binary["role"], "status");
    }

    // RTL mirrors the diff toolbar controls while keeping close at the inline end.
    let mut s = crate::init();
    let mut owner = sample_ui(Repository::Git);
    owner.mode = Mode::Changes;
    owner.replace_preview(Preview {
        source: Source::Local(Section::Staged),
        path: "src/app.rs".into(),
        original_path: None,
    });
    owner.accept(
        Lane::Preview,
        Value::Preview(Diff::Text {
            before: "a\n".into(),
            after: "b\n".into(),
        }),
    );
    s.git.owner = Some(owner);
    let mut rt = Runtime::new(s, render_reader_rtl, (720.0, 520.0), Env::new(false, 1.0));
    settle(&mut rt);
    let elements = rt.elements();
    let mode_btn = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("git-diff-mode"))
        .expect("rtl git-diff-mode");
    let close_btn = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("git-diff-close"))
        .expect("rtl git-diff-close");
    assert!(
        close_btn.rect[0] < mode_btn.rect[0],
        "RTL diff toolbar must mirror controls: close={} mode={}",
        close_btn.rect[0],
        mode_btn.rect[0]
    );
}

#[test]
fn row_actions_stay_revealed_on_mobile_viewport_and_hidden_at_rest_on_desktop() {
    let mut rt_wide = Runtime::new(
        crate::init(),
        |s, cx| crate::settings::render(s, cx, |cx| crate::shell::view(s, cx, |_, _| rune::el())),
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    settle(&mut rt_wide);
    assert!(rt_wide.state.shell.width() >= 768.0);
    assert!(
        !super::view::reveal_row_actions_at_rest(&rt_wide.state),
        "wide desktop viewport should keep inactive row actions hidden at rest"
    );

    let mut rt_narrow = Runtime::new(
        crate::init(),
        |s, cx| crate::settings::render(s, cx, |cx| crate::shell::view(s, cx, |_, _| rune::el())),
        (390.0, 844.0),
        Env::new(true, 1.0),
    );
    settle(&mut rt_narrow);
    assert!(rt_narrow.state.shell.width() > 0.0 && rt_narrow.state.shell.width() < 768.0);
    assert!(
        super::view::reveal_row_actions_at_rest(&rt_narrow.state),
        "touch/mobile viewport must keep row actions visible at rest"
    );
}

#[test]
fn no_session_notice_renders_exactly_once_across_workspace_changes_and_commits() {
    let mut s = crate::init();
    let mut owner = sample_ui(Repository::Git);
    owner.backend.session.clear();
    let backend = owner.backend.clone();
    let project = crate::catalog::Project {
        id: backend.workspace.clone(),
        path: "D:/repo".into(),
        temporary: false,
    };
    let mut launcher = crate::launcher::Launcher::new(s.wake.clone());
    launcher.project = Some(project);
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    crate::files::bind(&mut s, &backend);
    assert!(s.files.is_some(), "files panel must bind for workspace tab");
    owner.mode = Mode::Workspace;
    s.git.owner = Some(owner);

    fn render_with_workspace(s: &State, cx: &mut Cx<State>) -> El {
        strings::with_locale("en", || {
            crate::settings::render(s, cx, |_| {
                super::panel(s, 360.0, crate::files::tree(s, 360.0, false))
            })
        })
    }

    let mut rt = Runtime::new(
        s,
        render_with_workspace,
        (360.0, 640.0),
        Env::new(true, 1.0),
    );
    settle(&mut rt);

    let workspace_text = strings::with_locale("en", || strings::t("filesPanel.noSessionSelected"));
    let changes_text = strings::with_locale("en", || {
        strings::t("instanceShell.gitChanges.noSessionSelected")
    });
    let commits_text =
        strings::with_locale("en", || strings::t("gitPanel.commits.noSessionSelected"));
    let count_notices = |rt: &Runtime<State>, expected_text: &str| {
        rt.elements()
            .iter()
            .filter(|el| {
                !el.exiting && el.role == "status" && el.text.as_deref() == Some(expected_text)
            })
            .count()
    };

    // Workspace tab with shell-managed files panel: rendered once with Workspace copy.
    assert_eq!(
        count_notices(&rt, workspace_text),
        1,
        "Workspace tab must show Workspace no-session notice once"
    );
    assert_eq!(
        count_notices(&rt, changes_text),
        0,
        "Workspace tab must not mention git changes"
    );

    // Changes tab (including with a lane read error): rendered once, structure preserved.
    rt.update(|s, _| {
        let ui = s.git.owner.as_mut().unwrap();
        ui.mode = Mode::Changes;
        ui.read_failed(Lane::Changes, GitError::UnexpectedResponse.into());
    });
    settle(&mut rt);
    assert_eq!(
        count_notices(&rt, changes_text),
        1,
        "Changes tab must show no-session notice once"
    );
    let tree = rt.accessibility_json();
    assert!(find_node(&tree, "git-error-changes").is_some());
    assert!(find_node(&tree, "git-section-staged").is_some());
    assert!(find_node(&tree, "git-section-unstaged").is_some());

    // Commits tab (including with a lane read error): rendered once with Commits copy.
    rt.update(|s, _| {
        let ui = s.git.owner.as_mut().unwrap();
        ui.mode = Mode::History;
        ui.read_failed(Lane::History, GitError::UnexpectedResponse.into());
    });
    settle(&mut rt);
    assert_eq!(
        count_notices(&rt, commits_text),
        1,
        "Commits tab must show Commits no-session notice once"
    );
    assert_eq!(
        count_notices(&rt, changes_text),
        0,
        "Commits tab must not mention git changes"
    );
    let tree = rt.accessibility_json();
    assert!(find_node(&tree, "git-error-history").is_some());
    assert!(find_node(&tree, "git-filter").is_some());

    // Workspace tab fallback when s.files is absent still shows the Workspace notice once.
    rt.update(|s, _| {
        s.files = None;
        s.git.owner.as_mut().unwrap().mode = Mode::Workspace;
    });
    settle(&mut rt);
    assert_eq!(
        count_notices(&rt, workspace_text),
        1,
        "Workspace fallback without files panel must show Workspace notice once"
    );
}

#[test]
fn worktree_picker_handles_150_worktrees_single_border_and_history_subject_size() {
    let mut s = crate::init();
    let mut owner = sample_ui(Repository::Git);
    let mut trees = Vec::with_capacity(150);
    trees.push(Worktree {
        slug: "root".into(),
        label: None,
        directory: "D:/CodeNomad".into(),
        service_directory: None,
        branch: Some("dev".into()),
        head: Some("abcdef123456".into()),
        missing: false,
    });
    for i in 1..150 {
        trees.push(Worktree {
            slug: format!("wt-{i:03}"),
            label: None,
            directory: format!("D:/CodeNomad/.codenomad/worktrees/wt-{i:03}"),
            service_directory: None,
            branch: (i % 5 != 0).then(|| format!("feat/branch-{i:03}")),
            head: Some(format!("{i:012x}")),
            missing: false,
        });
    }
    owner.accept(
        Lane::Worktrees,
        Value::Worktrees(Worktrees {
            repository: Repository::Git,
            default_directory: None,
            non_removable: Default::default(),
            trees,
        }),
    );
    owner.mode = Mode::History;
    owner.accept(
        Lane::History,
        Value::History(
            Page {
                head: Some("deadbeef12345678".into()),
                commits: vec![Commit {
                    id: "deadbeef12345678".into(),
                    subject: "feat(files): worktree picker and commit list layout".into(),
                    author: "Developer".into(),
                    date: "2026-11-28T23:00:00Z".into(),
                    refs: "HEAD -> dev".into(),
                }],
                has_more: false,
            },
            false,
        ),
    );
    s.git.owner = Some(owner);

    fn render_panel_fr(s: &State, cx: &mut Cx<State>) -> El {
        strings::with_locale("fr", || {
            crate::settings::render(s, cx, |_| super::view::panel(s, 360.0, rune::el()))
        })
    }

    // Before inventory arrives, the worktree picker falls back to the workspace folder basename.
    let mut pre = crate::init();
    let mut pre_owner = sample_ui(Repository::Git);
    pre_owner.inventory = None;
    pre.git.owner = Some(pre_owner);
    let mut pre_rt = Runtime::new(pre, render_panel_fr, (360.0, 640.0), Env::new(true, 1.0));
    settle(&mut pre_rt);
    assert!(
        pre_rt
            .elements()
            .iter()
            .any(|el| el.text.as_deref() == Some("repo")
                && el.path.contains("/git-worktree-trigger/")),
        "worktree trigger must display workspace basename before inventory arrives"
    );

    let mut rt = Runtime::new(s, render_panel_fr, (360.0, 640.0), Env::new(true, 1.0));
    settle(&mut rt);

    // Closed worktree trigger renders SelectAppearance::Field's single inset ring (no duplicate outer border).
    let elements = rt.elements();
    let trigger = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("git-worktree-trigger"))
        .expect("git-worktree-trigger");
    assert_eq!(
        trigger.border_color, None,
        "worktree trigger must not add a duplicate outer border"
    );
    let subject = elements
        .iter()
        .find(|el| {
            el.text.as_deref() == Some("feat(files): worktree picker and commit list layout")
        })
        .expect("commit subject");
    assert!(
        subject.rect[3] >= 17.5 && subject.rect[3] <= 38.0,
        "12px commit subject height must match 18px line height (1-2 wrapped lines), got {}",
        subject.rect[3]
    );

    // Opening picker exposes all 150 worktrees formatted `dossier · branche` / `dossier · HEAD détachée`
    // inside a height-bounded scrollable popup.
    click(&mut rt, "git-worktree-trigger");
    let open_elements = rt.elements();
    let listbox = open_elements
        .iter()
        .find(|el| el.key.as_deref() == Some("git-worktree-content"))
        .expect("git-worktree-content");
    assert!(
        listbox.rect[3] > 100.0 && listbox.rect[3] <= 240.0,
        "150-worktree popup listbox must stay height-bounded, got {}",
        listbox.rect[3]
    );
    assert!(
        open_elements
            .iter()
            .any(|el| el.key.as_deref() == Some("git-worktree-scroll-area")),
        "150-worktree popup must mount its scrollable viewport"
    );
    let tree = rt.accessibility_json();
    let json = tree.to_string();
    assert!(json.contains("CodeNomad · dev"), "missing root option");
    assert!(
        json.contains("wt-005 · HEAD détachée"),
        "missing detached HEAD French option"
    );
    assert!(
        json.contains("wt-149 · feat/branch-149"),
        "missing 150th worktree option"
    );
}

#[test]
fn commit_row_without_refs_matches_solid_56px_height() {
    let mut s = crate::init();
    let mut owner = sample_ui(Repository::Git);
    owner.mode = Mode::History;
    owner.accept(
        Lane::History,
        Value::History(
            Page {
                head: Some("1111111111111111".into()),
                commits: vec![
                    Commit {
                        id: "1111111111111111".into(),
                        subject: "fix: short commit".into(),
                        author: "Developer".into(),
                        date: "2026-11-29T10:00:00Z".into(),
                        refs: String::new(),
                    },
                    Commit {
                        id: "2222222222222222".into(),
                        subject: "fix: tagged commit".into(),
                        author: "Developer".into(),
                        date: "2026-11-29T09:00:00Z".into(),
                        refs: "HEAD -> dev".into(),
                    },
                ],
                has_more: false,
            },
            false,
        ),
    );
    s.git.owner = Some(owner);

    let mut rt = Runtime::new(s, render_panel, (420.0, 640.0), Env::new(true, 1.0));
    settle(&mut rt);

    let elements = rt.elements();
    let plain = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("git-commit-1111111111111111"))
        .expect("plain commit row");
    let tagged = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("git-commit-2222222222222222"))
        .expect("tagged commit row");

    // Solid: 8px top + 8px bottom + 1px border + 18px subject + 4px gap + 16.5px meta = 55.5px (~56px).
    assert!(
        (plain.rect[3] - 55.5).abs() <= 1.0,
        "single-line commit row without refs must be ~56px (55.5px), got {}",
        plain.rect[3]
    );
    // With refs: adds 16.5px refs line + 4px gap = 76.0px.
    assert!(
        (tagged.rect[3] - 76.0).abs() <= 1.0,
        "commit row with refs must include refs height (~76px), got {}",
        tagged.rect[3]
    );
}
