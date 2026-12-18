use super::*;
use crate::files::test_http::{Http, wait};
use codenomad_client::git::{Change, Commit, Section, Status};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use rune_theme_codenomad::git_panel as theme;

mod dialog_and_lifecycle;
mod status_and_scope;
mod wire_and_errors;

pub(super) fn modified(path: &str, staged: bool, unstaged: bool) -> Status {
    let delta = Change {
        kind: "modified".into(),
        additions: 3,
        deletions: 1,
    };
    Status {
        path: path.into(),
        original_path: None,
        whitespace_only: false,
        staged: staged.then(|| delta.clone()),
        unstaged: unstaged.then_some(delta),
    }
}

fn untracked(path: &str) -> Status {
    Status {
        path: path.into(),
        original_path: None,
        whitespace_only: false,
        staged: None,
        unstaged: Some(Change {
            kind: "untracked".into(),
            additions: 5,
            deletions: 0,
        }),
    }
}

fn renamed(old_path: &str, new_path: &str) -> Status {
    Status {
        path: new_path.into(),
        original_path: Some(old_path.into()),
        whitespace_only: false,
        staged: Some(Change {
            kind: "renamed".into(),
            additions: 1,
            deletions: 1,
        }),
        unstaged: None,
    }
}

fn added_staged(path: &str, also_unstaged: bool) -> Status {
    Status {
        path: path.into(),
        original_path: None,
        whitespace_only: false,
        staged: Some(Change {
            kind: "added".into(),
            additions: 4,
            deletions: 0,
        }),
        unstaged: also_unstaged.then(|| Change {
            kind: "modified".into(),
            additions: 1,
            deletions: 0,
        }),
    }
}

pub(super) fn render_panel(s: &crate::State, cx: &mut rune::Cx<crate::State>) -> rune::El {
    crate::strings::with_locale("en", || {
        crate::settings::render(s, cx, |_| {
            rune_theme_codenomad::layout::with_overlays(
                panel(s, 420.0, rune::el()),
                discard_overlay(s).into_iter().collect(),
            )
        })
    })
}

fn render_compact_panel(s: &crate::State, cx: &mut rune::Cx<crate::State>) -> rune::El {
    crate::strings::with_locale("en", || {
        crate::settings::render(s, cx, |_| {
            rune_theme_codenomad::layout::with_overlays(
                panel(s, 260.0, rune::el()),
                discard_overlay(s).into_iter().collect(),
            )
        })
    })
}

pub(super) fn settle(rt: &mut Runtime<crate::State>) {
    for _ in 0..4 {
        rt.update(|s, tx| {
            super::menu::poll(s, tx);
        });
        rt.frame(1.0 / 60.0);
    }
}

pub(super) fn click(rt: &mut Runtime<crate::State>, key: &str) {
    if let Some((prefix, path)) = key.split_once(":discard:") {
        let trigger = format!("{prefix}:menu:{path}:trigger");
        let (tx, ty) = rt
            .find(&trigger)
            .unwrap_or_else(|| panic!("missing menu trigger {trigger}"));
        rt.pointer_down(tx, ty);
        rt.pointer_up(tx, ty);
        settle(rt);
        let item = format!("{prefix}:menu:{path}:item:discard");
        let (ix, iy) = rt
            .find(&item)
            .unwrap_or_else(|| panic!("missing menu discard item {item}"));
        rt.pointer_down(ix, iy);
        rt.pointer_up(ix, iy);
        settle(rt);
        return;
    }
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing key {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn press_key(rt: &mut Runtime<crate::State>, key: Key) {
    let ev = KeyEvent {
        key,
        mods: Mods::default(),
    };
    rt.key(ev.clone());
    rt.key_up(ev);
    settle(rt);
}

pub(super) fn find_node<'a>(
    node: &'a rune::rune_json::Value,
    key: &str,
) -> Option<&'a rune::rune_json::Value> {
    if node.get("key").and_then(|v| v.as_str()) == Some(key) {
        return Some(node);
    }
    node.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| find_node(child, key))
}

fn collect_text(node: &rune::rune_json::Value, out: &mut Vec<String>) {
    for field in ["name", "label", "value"] {
        if let Some(s) = node.get(field).and_then(|v| v.as_str())
            && !s.is_empty()
        {
            out.push(s.to_owned());
        }
    }
    if let Some(children) = node.get("children").and_then(|v| v.as_array()) {
        for child in children {
            collect_text(child, out);
        }
    }
}

pub(super) fn has_state(node: &rune::rune_json::Value, flag: &str) -> bool {
    node.get("states")
        .and_then(|v| v.as_array())
        .is_some_and(|list| list.iter().any(|v| v.as_str() == Some(flag)))
}

pub(super) fn make_state(
    backend: Backend,
    wake: Wake,
    head: Option<String>,
    rows: Vec<Status>,
    commits: Vec<Commit>,
) -> crate::State {
    let mut state = crate::init();
    let mut owner = Ui::new(backend, Some("D:/repo".into()), Reads::default(), wake);
    owner.online = true;
    owner.shown = true;
    owner.mode = Mode::Changes;
    owner.accept(
        Lane::Worktrees,
        Value::Worktrees(Worktrees {
            repository: Repository::Git,
            default_directory: None,
            non_removable: Default::default(),
            trees: vec![Worktree {
                slug: "root".into(),
                label: None,
                directory: "D:/repo".into(),
                service_directory: None,
                branch: Some("main".into()),
                head: head.clone(),
                missing: false,
            }],
        }),
    );
    owner.accept(
        Lane::Changes,
        Value::Changes(rows, None, owner.index_revision),
    );
    if !commits.is_empty() {
        owner.accept(
            Lane::History,
            Value::History(
                Page {
                    head,
                    commits,
                    has_more: false,
                },
                false,
            ),
        );
    }
    state.git.owner = Some(owner);
    state
}

pub(super) fn dummy_backend() -> Backend {
    Backend {
        base: "http://127.0.0.1:1/".into(),
        workspace: "workspace".into(),
        session: "session".into(),
        client: codenomad_client::http::Http::new().unwrap(),
        client_id: "test".into(),
        session_directory: None,
        fresh_mode: false,
    }
}
