mod placement;

use super::{
    actions::{confirm_delete, submit_create},
    *,
};
use crate::{gallery::shell::fixture, init, strings};
use rune::{Cx, El, Env, Runtime};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

fn english(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("en", || crate::view(s, cx))
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..6 {
        rt.frame(1.0 / 60.0);
    }
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing key {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn wire_wake(s: &mut State) -> std::sync::mpsc::Receiver<()> {
    let (wake, rx) = crate::files::test_http::wake_channel();
    if let Some(l) = s.screen.launcher_mut() {
        l.wake = wake.clone();
    }
    s.wake = wake;
    rx
}

fn wait_frame(
    rt: &mut Runtime<State>,
    woken: &std::sync::mpsc::Receiver<()>,
    label: &str,
    mut done: impl FnMut(&State) -> bool,
) {
    crate::files::test_http::wait_woken(woken, Duration::from_secs(3), label, || {
        rt.frame(1.0 / 60.0);
        done(&rt.state)
    });
}

struct MockRouterGuard {
    addr: std::net::SocketAddr,
    stop: Arc<std::sync::atomic::AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Drop for MockRouterGuard {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn mock_router(
    handler: impl Fn(&str) -> (&'static str, String) + Send + 'static,
    _max_requests: usize,
) -> (String, Arc<Mutex<Vec<String>>>, MockRouterGuard) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let socket_addr = listener.local_addr().unwrap();
    let addr = format!("http://{socket_addr}/");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_bg = seen.clone();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_bg = stop.clone();
    let handle = thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            if stop_bg.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            if n == 0 {
                continue;
            }
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let first_line = req.lines().next().unwrap_or("");
            seen_bg.lock().unwrap().push(req.clone());
            let (status, body) = handler(first_line);
            let mime = if first_line.starts_with("GET /api/events") {
                "text/event-stream"
            } else {
                "application/json"
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });
    (
        addr,
        seen,
        MockRouterGuard {
            addr: socket_addr,
            stop,
            handle: Some(handle),
        },
    )
}

fn ready_state_with_server(base: &str, trees: Vec<Worktree>) -> State {
    let mut s = init();
    fixture(&mut s);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let mut backend = Backend::unauthenticated(base).unwrap();
    backend.workspace = project.id.clone();
    backend.session = "ses-1".into();
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(backend.clone());
    }
    let mut ui = workspace::Ui::new();
    ui.mark_ready();
    s.workspace = Some(ui);
    s.phase = crate::Phase::Ready;
    workspace::opened(&mut s, &project);
    let _ = workspace::bound(&mut s, &backend);
    let mut agent = crate::agent::Ui::new(crate::agent::start(backend.clone(), s.wake.clone()));
    agent.fixture_ready();
    s.agent = Some(agent);
    crate::git::connected(&mut s, &backend);
    let worktrees = Worktrees {
        repository: Repository::Git,
        default_directory: None,
        non_removable: Default::default(),
        trees,
    };
    crate::git::fixture_inventory(&mut s, worktrees.clone());
    crate::settings::fixture_config(&mut s, base, serde_json::json!({}));
    crate::settings::fixture_appearance(&mut s, "codenomad-light", "codenomad-dark", "auto");
    fixture_worktrees(&mut s, worktrees);
    s
}

fn sample_trees() -> Vec<Worktree> {
    vec![
        Worktree {
            slug: "root".into(),
            label: Some("main".into()),
            directory: "/repo".into(),
            service_directory: None,
            branch: Some("main".into()),
            head: None,
            missing: false,
        },
        Worktree {
            slug: "feat-wt".into(),
            label: Some("feat-wt".into()),
            directory: "/repo/.codenomad/worktrees/feat-wt".into(),
            service_directory: None,
            branch: Some("feat-wt".into()),
            head: None,
            missing: false,
        },
    ]
}

#[test]
fn fresh_inventory_never_changes_the_confirmed_delete_target() {
    let (base, seen, _handle) = mock_router(
        |_| {
            (
                "200 OK",
                r#"{"gitAvailable":true,"isGitRepo":true,"worktrees":[
                {"slug":"root","directory":"/repo"},
                {"slug":"other","directory":"/repo/other"},
                {"slug":"main","directory":"/main","removable":false}
            ]}"#
                .into(),
            )
        },
        5,
    );
    let mut s = ready_state_with_server(&base, sample_trees());
    let woken = wire_wake(&mut s);
    let mut tx = Tx::default();
    assert!(open_delete(&mut s, "feat-wt".into(), None, &mut tx));
    crate::files::test_http::wait_woken(&woken, Duration::from_secs(3), "inventory read", || {
        poll(&mut s, &mut tx);
        s.shell.worktree_dialogs.inventory_read.is_none()
    });
    assert!(s.shell.worktree_dialogs.delete.is_none());
    let removable = s.shell.worktree_dialogs.removable_trees();
    assert_eq!(
        removable
            .iter()
            .map(|tree| tree.slug.as_str())
            .collect::<Vec<_>>(),
        ["other"]
    );
    confirm_delete(&mut s, "feat-wt", &mut tx);
    confirm_delete(&mut s, "other", &mut tx);
    assert!(s.shell.worktree_dialogs.delete.is_none());
    assert!(
        !seen
            .lock()
            .unwrap()
            .iter()
            .any(|req| req.starts_with("DELETE "))
    );
}

fn creation_reply(line: &str, moved: &std::cell::Cell<bool>) -> serde_json::Value {
    use serde_json::json;
    let target = "/repo/.codenomad/worktrees/wt-new";
    let directory = if moved.get() { target } else { "/repo" };
    let root = json!({"id":"ses-1","title":"Root","location":{"directory":directory},
        "listWorktreeSlug": if moved.get() { "wt-new" } else { "root" }});
    if line.starts_with("POST ") && line.contains("/worktrees ") {
        json!({"slug":"wt-new","directory":target,"branch":"wt-new"})
    } else if line.starts_with("POST ") && line.contains("/sessions/ses-1/worktree ") {
        moved.set(true);
        json!({"worktreeSlug":"wt-new","rootSessionId":"ses-1","sessionIds":["ses-1","ses-child"]})
    } else if line.contains("/instance/api/location?") {
        json!({"data":{"directory":"/repo","project":{"id":"proj-1"}}})
    } else if line.contains("/instance/api/session/ses-1 ") {
        json!({"data":root})
    } else if line.contains("/instance/api/session?project=proj-1") {
        json!({"data":[root,{"id":"ses-child","parentID":"ses-1","location":{"directory":directory}}],"cursor":{}})
    } else if line.contains("/session/active?") {
        json!({"data":{}})
    } else if line.contains("/worktrees") {
        json!({"gitAvailable":true,"isGitRepo":true,"worktrees":[
            {"slug":"root","branch":"main","directory":"/repo"},
            {"slug":"wt-new","branch":"wt-new","directory":target}]})
    } else {
        json!({"sessions":[]})
    }
}

#[test]
fn create_worktree_from_composer_selector_validates_posts_and_closes() {
    let moved = std::cell::Cell::new(false);
    let (base, seen, _handle) = mock_router(
        move |line| {
            let status = if line.starts_with("POST ") && line.contains("/worktrees ") {
                "201 Created"
            } else {
                "200 OK"
            };
            (status, creation_reply(line, &moved).to_string())
        },
        16,
    );
    let mut s = ready_state_with_server(&base, sample_trees());
    let woken = wire_wake(&mut s);
    let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
    rt.on_key =
        Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    rt.poll = Some(|s, _now, tx| crate::shell::poll(s, tx));
    settle(&mut rt);

    // SH15: no invented worktree footer bar at the bottom of the sessions sidebar.
    assert!(rt.find("worktree-sidebar-bar").is_none());
    assert!(rt.find("worktree-create-open").is_none());
    assert!(rt.find("worktree-delete-open").is_none());

    // Create action lives inside the composer `Worktree:` selector menu.
    click(&mut rt, rune_theme_codenomad::composer::WORKTREE_TRIGGER);
    assert!(
        rt.find(rune_theme_codenomad::composer::WORKTREE_MENU)
            .is_some()
    );
    assert!(
        rt.find("session-worktree-delete-root").is_none(),
        "root workspace must never expose a delete action"
    );
    assert!(rt.find("session-worktree-delete-feat-wt").is_some());
    click(&mut rt, rune_theme_codenomad::composer::WORKTREE_CREATE);
    assert!(is_open(&rt.state));
    assert!(rt.find(theme::CREATE_DIALOG).is_some());

    // "root" is invalid; confirm stays disabled.
    rt.update(|s, _| {
        s.shell.worktree_dialogs.create.as_mut().unwrap().input = TextEdit::new("root");
    });
    settle(&mut rt);
    click(&mut rt, theme::CREATE_CONFIRM);
    assert!(
        !rt.state
            .shell
            .worktree_dialogs
            .create
            .as_ref()
            .unwrap()
            .submitting
    );

    // Valid slug submits and closes after HTTP response.
    rt.update(|s, _| {
        s.shell.worktree_dialogs.create.as_mut().unwrap().input = TextEdit::new("wt-new");
    });
    settle(&mut rt);
    click(&mut rt, theme::CREATE_CONFIRM);

    wait_frame(&mut rt, &woken, "create dialog completion", |s| !is_open(s));

    let requests = seen.lock().unwrap().clone();
    assert!(
        requests
            .iter()
            .any(|req| req.starts_with("POST /api/workspaces/")
                && req.contains("\"slug\":\"wt-new\"")),
        "expected POST worktrees request, got {requests:?}"
    );
    assert_eq!(
        requests
            .iter()
            .filter(|req| req.starts_with("POST ")
                && req.contains("/sessions/ses-1/worktree ")
                && req.contains("\"worktreeSlug\":\"wt-new\""))
            .count(),
        1
    );
    assert_eq!(crate::git::placement(&rt.state), Some("wt-new"));
    assert!(!crate::git::placement_unconfirmed(&rt.state));
    assert_eq!(
        rt.state
            .transcript_display
            .messages
            .backend()
            .unwrap()
            .session_directory
            .as_deref(),
        Some("/repo/.codenomad/worktrees/wt-new")
    );
}

#[test]
fn delete_worktree_shows_classified_dirty_error_and_copies_raw_and_sanitized() {
    let (base, seen, _handle) = mock_router(
        |line| {
            if line.starts_with("DELETE ") && line.contains("/worktrees/feat-wt") {
                (
                    "409 Conflict",
                    r#"{"error":"D:\\CodeNomad\\wt contains modified or untracked files, use --force to delete it"}"#.into(),
                )
            } else if line.contains("/worktrees") {
                (
                    "200 OK",
                    r#"{"gitAvailable":true,"isGitRepo":true,"worktrees":[{"slug":"root","branch":"main","directory":"/repo"},{"slug":"feat-wt","branch":"feat-wt","directory":"/repo/.codenomad/worktrees/feat-wt"}]}"#.into(),
                )
            } else {
                ("200 OK", r#"{"sessions":[]}"#.into())
            }
        },
        16,
    );
    let mut s = ready_state_with_server(&base, sample_trees());
    let woken = wire_wake(&mut s);
    let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.on_key =
        Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    rt.poll = Some(|s, _now, tx| crate::shell::poll(s, tx));
    settle(&mut rt);

    // SH15: delete action lives inside the composer `Worktree:` selector menu, never in a sidebar footer.
    assert!(rt.find("worktree-sidebar-bar").is_none());
    click(&mut rt, rune_theme_codenomad::composer::WORKTREE_TRIGGER);
    assert!(
        rt.find(rune_theme_codenomad::composer::WORKTREE_MENU)
            .is_some()
    );
    click(&mut rt, "session-worktree-delete-feat-wt");
    assert!(rt.find(theme::DELETE_DIALOG).is_some());
    // Without `force-worktree-delete` capability, Force checkbox must stay hidden and unchecked,
    // and root MUST never be selected.
    assert!(rt.find(theme::DELETE_FORCE).is_none());
    let dlg = rt.state.shell.worktree_dialogs.delete.as_ref().unwrap();
    assert!(!dlg.can_force);
    assert!(!dlg.force);
    assert_eq!(dlg.selected_slug, "feat-wt");

    click(&mut rt, theme::DELETE_CONFIRM);
    wait_frame(&mut rt, &woken, "delete error", |s| {
        s.shell
            .worktree_dialogs
            .delete
            .as_ref()
            .and_then(|d| d.error.as_ref())
            .is_some()
    });
    settle(&mut rt);

    // Request must NOT include force=true when checkbox was unchecked.
    let reqs = seen.lock().unwrap().clone();
    assert!(
        reqs.iter()
            .any(|req| req.starts_with("DELETE /api/workspaces/") && !req.contains("force=")),
        "expected non-forced DELETE, got {reqs:?}"
    );

    // Classified cause & copy actions render cleanly.
    assert!(
        rt.find(theme::DELETE_COPY_RAW).is_some(),
        "missing DELETE_COPY_RAW; elements={:?}",
        rt.elements()
            .iter()
            .filter_map(|e| e.key.as_deref())
            .collect::<Vec<_>>()
    );
    assert!(rt.find(theme::DELETE_COPY_SANITIZED).is_some());
    click(&mut rt, theme::DELETE_COPY_RAW);
    assert!(
        clipboard
            .text()
            .unwrap_or_default()
            .contains("D:\\CodeNomad\\wt")
    );
    click(&mut rt, theme::DELETE_COPY_SANITIZED);
    assert!(clipboard.text().unwrap_or_default().contains("[path]"));
}

#[test]
fn force_delete_must_be_confirmed_for_the_selected_checkout() {
    let replaced = Arc::new(AtomicBool::new(false));
    let switch = replaced.clone();
    let (base, seen, _handle) = mock_router(
        move |line| {
            if line.contains("/api/meta") {
                return (
                    "200 OK",
                    r#"{"serverId":"force-fixture","apiContract":1,"capabilities":["force-worktree-delete"]}"#.into(),
                );
            }
            if line.starts_with("DELETE ") {
                return ("204 No Content", String::new());
            }
            if line.contains("/worktrees") {
                let slug = if switch.load(Ordering::SeqCst) {
                    "new-wt"
                } else {
                    "feat-wt"
                };
                return ("200 OK", serde_json::json!({
                    "gitAvailable":true, "isGitRepo":true, "worktrees":[
                        {"slug":"root","branch":"main","directory":"/repo"},
                        {"slug":slug,"branch":slug,"directory":format!("/repo/.codenomad/worktrees/{slug}")}
                    ]
                }).to_string());
            }
            ("200 OK", r#"{"sessions":[]}"#.into())
        },
        16,
    );
    let mut s = ready_state_with_server(&base, sample_trees());
    let woken = wire_wake(&mut s);
    let (backend, project, _) = active_scope(&s).unwrap();
    platform::block_on(backend.attest_server()).unwrap();
    let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
    rt.poll = Some(|s, _now, tx| crate::shell::poll(s, tx));
    settle(&mut rt);
    click(&mut rt, rune_theme_codenomad::composer::WORKTREE_TRIGGER);
    click(&mut rt, "session-worktree-delete-feat-wt");
    click(&mut rt, theme::DELETE_FORCE);
    assert!(
        rt.state
            .shell
            .worktree_dialogs
            .delete
            .as_ref()
            .unwrap()
            .force
    );

    replaced.store(true, Ordering::SeqCst);
    rt.update(move |s, _| on_worktrees_changed(s, &project.id));
    wait_frame(
        &mut rt,
        &woken,
        "confirmation close after target disappeared",
        |s| !is_open(s),
    );
    assert!(
        !seen
            .lock()
            .unwrap()
            .iter()
            .any(|req| req.starts_with("DELETE "))
    );
    rt.update(|s, tx| {
        assert!(open_delete(s, "new-wt".into(), None, tx));
        assert!(!s.shell.worktree_dialogs.delete.as_ref().unwrap().force);
    });
    settle(&mut rt);
    click(&mut rt, theme::DELETE_FORCE);
    click(&mut rt, theme::DELETE_CONFIRM);
    wait_frame(&mut rt, &woken, "forced deletion", |s| !is_open(s));
    let requests = seen.lock().unwrap();
    let mut deletes = requests.iter().filter(|req| req.starts_with("DELETE "));
    assert!(
        deletes
            .next()
            .unwrap()
            .contains("/worktrees/new-wt?force=true ")
    );
    assert!(deletes.next().is_none());
}

#[test]
fn worktrees_changed_event_during_open_conversation_refreshes_inventory_and_enables_delete() {
    let (base, _seen, _handle) = mock_router(
        |line| {
            if line.contains("/worktrees") {
                (
                    "200 OK",
                    r#"{"gitAvailable":true,"isGitRepo":true,"worktrees":[{"slug":"root","branch":"main","directory":"/repo"},{"slug":"external-wt","branch":"external-wt","directory":"/repo/.codenomad/worktrees/external-wt"}]}"#.into(),
                )
            } else {
                ("200 OK", r#"{"sessions":[]}"#.into())
            }
        },
        8,
    );
    // Start with only root worktree -> Delete is initially disabled.
    let root_only = vec![Worktree {
        slug: "root".into(),
        label: Some("main".into()),
        directory: "/repo".into(),
        service_directory: None,
        branch: Some("main".into()),
        head: None,
        missing: false,
    }];
    let mut s = ready_state_with_server(&base, root_only);
    let woken = wire_wake(&mut s);
    let ws_id = s
        .screen
        .launcher()
        .unwrap()
        .project
        .as_ref()
        .unwrap()
        .id
        .clone();
    assert!(!can_delete(&s));

    let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
    rt.poll = Some(|s, _now, tx| crate::shell::poll(s, tx));
    settle(&mut rt);

    // Simulate an open-conversation WorkspaceEvent::WorktreesChanged arriving through
    // `workspace::mission_event` (same call site as `chat/events.rs`).
    rt.update(move |s, _| {
        workspace::mission_event(
            s,
            Some(&WorkspaceEvent::WorktreesChanged {
                workspace_id: ws_id.clone(),
            }),
        );
    });

    wait_frame(
        &mut rt,
        &woken,
        "WorktreesChanged inventory refresh",
        can_delete,
    );
    assert!(can_delete(&rt.state));
}

#[test]
fn worktrees_changed_uses_cached_read_and_skips_fencing_when_git_matches() {
    let changed = Arc::new(AtomicBool::new(false));
    let changed_srv = changed.clone();
    let (base, seen, _handle) = mock_router(
        move |line| {
            if line.contains("/worktrees") {
                let body = if changed_srv.load(Ordering::SeqCst) {
                    r#"{"gitAvailable":true,"isGitRepo":true,"worktrees":[{"slug":"root","branch":"main","directory":"/repo"},{"slug":"wt2","branch":"wt2","directory":"/repo/.codenomad/worktrees/wt2"}]}"#
                } else {
                    r#"{"gitAvailable":true,"isGitRepo":true,"worktrees":[{"slug":"root","branch":"main","directory":"/repo"}]}"#
                };
                ("200 OK", body.into())
            } else {
                ("200 OK", r#"{"sessions":[]}"#.into())
            }
        },
        12,
    );
    let root_only = vec![Worktree {
        slug: "root".into(),
        label: None,
        directory: "/repo".into(),
        service_directory: None,
        branch: Some("main".into()),
        head: None,
        missing: false,
    }];
    let mut s = ready_state_with_server(&base, root_only);
    let woken = wire_wake(&mut s);
    let ws_id = s
        .screen
        .launcher()
        .unwrap()
        .project
        .as_ref()
        .unwrap()
        .id
        .clone();
    s.git
        .owner
        .as_mut()
        .unwrap()
        .clear_worktrees_dirty_for_test();

    let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
    rt.poll = Some(|s, _now, tx| crate::shell::poll(s, tx));
    settle(&mut rt);
    seen.lock().unwrap().clear();

    // 1. Identical inventory: cached GET /worktrees (no ?fresh=true) and no redundant git::Ui fence.
    let ws_id_first = ws_id.clone();
    rt.update(move |s, _| on_worktrees_changed(s, &ws_id_first));
    wait_frame(&mut rt, &woken, "inventory read", |s| {
        s.shell.worktree_dialogs.inventory_read.is_none()
    });

    {
        let requests = seen.lock().unwrap();
        let wt_reqs: Vec<&String> = requests
            .iter()
            .filter(|r| r.contains("/worktrees"))
            .collect();
        assert_eq!(wt_reqs.len(), 1);
        assert!(
            !wt_reqs[0].contains("fresh=true"),
            "on_worktrees_changed must use cached GET /worktrees: {:?}",
            wt_reqs
        );
    }
    assert!(
        !rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .worktrees_dirty_for_test(),
        "identical inventory must not fence or re-dirty git::Ui"
    );

    // 2. Changed inventory: fences git::Ui with cached mode (dirty=true, fresh=false).
    changed.store(true, Ordering::SeqCst);
    rt.update(move |s, _| on_worktrees_changed(s, &ws_id));
    wait_frame(&mut rt, &woken, "second inventory read", |s| {
        s.shell.worktree_dialogs.inventory_read.is_none()
    });
    let owner = rt.state.git.owner.as_ref().unwrap();
    assert!(
        owner.worktrees_dirty_for_test(),
        "changed inventory must dirty git::Ui"
    );
    assert!(
        !owner.worktrees_fresh_for_test(),
        "fencing after a fresh server inventory must keep git::Ui on cached mode"
    );
}

#[test]
fn inventory_retry_backs_off_exponentially_and_caps_passive_retries() {
    // Exponential backoff: 5s -> 10s -> 20s -> 40s -> 80s -> 160s -> 300s (capped).
    assert_eq!(Host::inventory_retry_delay(0), Duration::from_secs(5));
    assert_eq!(Host::inventory_retry_delay(1), Duration::from_secs(10));
    assert_eq!(Host::inventory_retry_delay(2), Duration::from_secs(20));
    assert_eq!(Host::inventory_retry_delay(3), Duration::from_secs(40));
    assert_eq!(Host::inventory_retry_delay(4), Duration::from_secs(80));
    assert_eq!(Host::inventory_retry_delay(5), Duration::from_secs(160));
    assert_eq!(Host::inventory_retry_delay(6), Duration::from_secs(300));
    assert_eq!(Host::inventory_retry_delay(10), Duration::from_secs(300));

    // Passive background retries stop after PASSIVE_INVENTORY_RETRY_CAP consecutive failures.
    let mut host = Host::default();
    for expected in 1..PASSIVE_INVENTORY_RETRY_CAP {
        host.schedule_inventory_retry();
        assert_eq!(host.inventory_retry_failures, expected);
        assert!(
            host.inventory_retry_at.is_some(),
            "failure {expected} should still schedule a passive retry"
        );
    }
    host.schedule_inventory_retry();
    assert_eq!(host.inventory_retry_failures, PASSIVE_INVENTORY_RETRY_CAP);
    assert!(
        host.inventory_retry_at.is_none(),
        "passive retries must stop at the failure cap when no dialog is open"
    );

    // Scope reset clears the failure counter.
    host.reset_scope(None);
    assert_eq!(host.inventory_retry_failures, 0);
    assert!(host.inventory_retry_at.is_none());

    // Real poll loop: Ok(Ok(_)) resets failures; passive failures stop at cap;
    // worktrees-changed event resets failures again.
    let (base, _seen, _handle) = mock_router(|_| ("500 Internal Server Error", "{}".into()), 8);
    let mut s = ready_state_with_server(&base, sample_trees());
    let (backend, project, _) = active_scope(&s).unwrap();
    let mut tx = Tx::default();
    poll(&mut s, &mut tx);
    s.shell.worktree_dialogs.inventory_read = None;

    for expected in 1..=PASSIVE_INVENTORY_RETRY_CAP {
        let (tx_res, rx_res) = bounded(1);
        tx_res.try_send(Err(false)).unwrap();
        s.shell.worktree_dialogs.inventory_read = Some((backend.clone(), rx_res));
        poll(&mut s, &mut tx);
        assert_eq!(s.shell.worktree_dialogs.inventory_retry_failures, expected);
        if expected < PASSIVE_INVENTORY_RETRY_CAP {
            assert!(s.shell.worktree_dialogs.inventory_retry_at.is_some());
        } else {
            assert!(s.shell.worktree_dialogs.inventory_retry_at.is_none());
        }
    }

    // Worktrees-changed resets backoff and starts a fresh read.
    on_worktrees_changed(&mut s, &project.id);
    assert_eq!(s.shell.worktree_dialogs.inventory_retry_failures, 0);
    assert!(s.shell.worktree_dialogs.inventory_retry_at.is_none());

    // Ok(Ok(_)) resets backoff counter.
    s.shell.worktree_dialogs.inventory_retry_failures = 3;
    let (tx_ok, rx_ok) = bounded(1);
    tx_ok
        .try_send(Ok(Worktrees {
            repository: Repository::Git,
            trees: sample_trees(),
            default_directory: None,
            non_removable: Default::default(),
        }))
        .unwrap();
    s.shell.worktree_dialogs.inventory_read = Some((backend, rx_ok));
    poll(&mut s, &mut tx);
    assert_eq!(s.shell.worktree_dialogs.inventory_retry_failures, 0);
    assert!(s.shell.worktree_dialogs.inventory_retry_at.is_none());
}

#[test]
fn vanished_delete_target_preserves_error_card_for_reading_and_copying() {
    let (base, _seen, _handle) = mock_router(
        |line| {
            if line.starts_with("DELETE ") && line.contains("/worktrees/feat-wt") {
                ("404 Not Found", r#"{"error":"Worktree not found"}"#.into())
            } else if line.contains("/worktrees") {
                (
                    "200 OK",
                    r#"{"gitAvailable":true,"isGitRepo":true,"worktrees":[{"slug":"root","branch":"main","directory":"/repo"}]}"#.into(),
                )
            } else {
                ("200 OK", r#"{"sessions":[]}"#.into())
            }
        },
        16,
    );
    let mut s = ready_state_with_server(&base, sample_trees());
    let woken = wire_wake(&mut s);
    let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
    rt.poll = Some(|s, _now, tx| crate::shell::poll(s, tx));
    settle(&mut rt);

    rt.update(|s, tx| {
        assert!(open_delete(s, "feat-wt".into(), None, tx));
        confirm_delete(s, "feat-wt", tx);
    });
    wait_frame(&mut rt, &woken, "delete error", |s| {
        !s.shell
            .worktree_dialogs
            .delete
            .as_ref()
            .is_some_and(|d| d.submitting || d.error.is_none())
    });
    // Wait deterministically for the post-error inventory refresh (which drops `feat-wt`)
    // to mark `target_gone` while keeping the dialog and error card open.
    wait_frame(
        &mut rt,
        &woken,
        "post-error inventory refresh marking target_gone",
        |s| {
            s.shell
                .worktree_dialogs
                .inventory
                .as_ref()
                .is_some_and(|inv| !inv.trees.iter().any(|t| t.slug == "feat-wt"))
                && s.shell
                    .worktree_dialogs
                    .delete
                    .as_ref()
                    .is_some_and(|d| d.target_gone)
        },
    );
    let dialog = rt
        .state
        .shell
        .worktree_dialogs
        .delete
        .as_ref()
        .expect("delete dialog must remain open so user can read/copy the error");
    assert!(dialog.error.is_some());
    assert!(dialog.target_gone);
}

#[test]
fn composer_worktree_menu_portals_once_restores_focus_and_yields_to_higher_surfaces() {
    use rune_theme_codenomad::composer::{WORKTREE_MENU, WORKTREE_TRIGGER};

    let mut s = ready_state_with_server("http://127.0.0.1:9/", sample_trees());
    workspace::set_right_panel_tab(&mut s, workspace::RightPanelTab::Files);
    let mut rt = Runtime::new(s, english, (1000.0, 520.0), Env::new(true, 1.0));
    rt.on_key =
        Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    settle(&mut rt);

    click(&mut rt, WORKTREE_TRIGGER);
    assert!(
        rt.portal_warnings().is_empty(),
        "{:?}",
        rt.portal_warnings()
    );
    let menu_nodes = rt
        .accessibility_tree()
        .nodes
        .iter()
        .filter(|(_, node)| node.author_id() == Some(WORKTREE_MENU))
        .count();
    assert_eq!(menu_nodes, 1);

    let esc = rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    };
    rt.key(esc.clone());
    rt.key_up(esc);
    settle(&mut rt);
    assert!(rt.find(WORKTREE_MENU).is_none());
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.focused && el.key.as_deref() == Some(WORKTREE_TRIGGER))
    );

    // Deferred transcript confirmation takes priority at render time and clears picker state on poll.
    click(&mut rt, WORKTREE_TRIGGER);
    assert!(rt.find(WORKTREE_MENU).is_some());
    rt.update(|s, _| {
        let scope = s.input_scope.clone();
        s.transcript_display
            .messages
            .fixture_turn_confirmation(&scope);
    });
    settle(&mut rt);
    assert!(rt.find(WORKTREE_MENU).is_none());
    assert!(crate::git::can_place(&rt.state));
    rt.update(|s, tx| {
        crate::git::poll(s, 0.0, tx);
    });
    settle(&mut rt);
    assert!(!crate::git::overlay_open(&rt.state));
    assert!(
        !rt.elements()
            .iter()
            .any(|el| el.focused && el.path.contains("/composer/"))
    );
    rt.update(|s, _| {
        let scope = s.input_scope.clone();
        s.transcript_display
            .messages
            .fixture_confirmation(&scope, None);
    });
    settle(&mut rt);
    assert!(rt.find(WORKTREE_MENU).is_none());

    // Floating drawer takes priority and dismisses the menu without resurrecting it on close.
    rt.set_viewport((520.0, 520.0), 1.0);
    settle(&mut rt);
    click(&mut rt, WORKTREE_TRIGGER);
    assert!(rt.find(WORKTREE_MENU).is_some());
    rt.update(|s, tx| crate::shell::toggle_panel(s, 1, tx));
    settle(&mut rt);
    assert!(rt.state.shell.has_floating());
    assert!(rt.find(WORKTREE_MENU).is_none());
    assert!(!crate::git::overlay_open(&rt.state));
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.focused && el.key.as_deref() == Some("right-panel-toggle"))
    );
    rt.update(|s, tx| crate::shell::toggle_panel(s, 1, tx));
    settle(&mut rt);
    assert!(!rt.state.shell.has_floating());
    assert!(rt.find(WORKTREE_MENU).is_none());
    assert!(
        rt.portal_warnings().is_empty(),
        "{:?}",
        rt.portal_warnings()
    );
}
