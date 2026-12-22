use super::*;
use crate::files::document::store::Store as Documents;
use codenomad_client::bounded;
use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

fn counted_wake_signal() -> (rune::Waker, Arc<AtomicUsize>, std::sync::mpsc::Receiver<()>) {
    let wakes = Arc::new(AtomicUsize::new(0));
    let count = wakes.clone();
    let (done, rx) = std::sync::mpsc::sync_channel(4);
    (
        Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
            let _ = done.try_send(());
        }),
        wakes,
        rx,
    )
}

fn completion_signal() -> (rune::Waker, std::sync::mpsc::Receiver<()>) {
    crate::files::test_http::wake_channel()
}

fn start_and_wait(state: &mut Persistence, root: PathBuf, documents: &Documents) {
    let (wake, loaded) = completion_signal();
    state.start(Some(root), documents, wake);
    loaded
        .recv_timeout(Duration::from_secs(3))
        .expect("profile load must finish");
}

#[test]
fn failed_profile_open_keeps_file_draft_updates_blocked_until_hydration() {
    let parent = std::env::temp_dir().join(codenomad_client::http::client_id().unwrap());
    fs::create_dir(&parent).unwrap();
    let root = parent.join("rune");
    let owner = crate::platform::block_on(Store::open(root.clone())).unwrap();
    owner.save_file_drafts(b"[]").unwrap();
    let documents = Documents::default();
    let mut state = Persistence::new();
    start_and_wait(&mut state, root.clone(), &documents);
    assert!(documents.file_draft_updates_blocked());
    assert!(state.poll_load().is_none());
    assert!(state.read_error);
    assert!(documents.file_draft_updates_blocked());
    drop(owner);
    state.retry();
    start_and_wait(&mut state, root, &documents);
    let (_, _, drafts) = state.poll_load().expect("profile retry must succeed");
    assert_eq!(drafts.unwrap().unwrap(), b"[]");
    assert!(documents.file_draft_updates_blocked());
    drop(state);
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn corrupt_window_snapshot_does_not_hide_the_file_sidecar() {
    let parent = std::env::temp_dir().join(codenomad_client::http::client_id().unwrap());
    fs::create_dir(&parent).unwrap();
    let root = parent.join("rune");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("state.json"), b"broken window snapshot").unwrap();
    fs::write(root.join("workspace-file-drafts.json"), b"[]").unwrap();
    let mut state = Persistence::new();
    start_and_wait(&mut state, root, &Documents::default());
    let loaded = state.poll_load().expect("profile load must succeed");
    assert!(state.read_error);
    assert!(loaded.0.is_none());
    assert_eq!(loaded.2.unwrap().unwrap(), b"[]");
    drop(state);
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn shell_restore_retry_reloads_repaired_window_snapshot() {
    let temp = TempDir::new();
    let root = temp.0.join("rune");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("state.json"), b"broken").unwrap();
    let mut s = crate::init();
    let mut ui = crate::workspace::Ui::new();
    start_and_wait(&mut ui.persistence, root.clone(), &s.documents);
    assert!(ui.persistence.poll_load().unwrap().0.is_none());
    assert!(ui.persistence.read_error && !ui.persistence.restore_read_error);

    let saved = Snapshot {
        revision: 7,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![super::super::Tab::Blank],
        active: Some(0),
    };
    fs::write(
        root.join("state.json"),
        super::super::encode(&saved).unwrap(),
    )
    .unwrap();
    let (wake, done) = completion_signal();
    s.wake = wake;
    s.workspace = Some(ui);
    crate::workspace::retry(&mut s, &mut rune::Tx::default());
    let p = &mut s.workspace.as_mut().unwrap().persistence;
    assert!(p.loading, "Retry must reload the repaired snapshot");
    done.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(p.poll_load().unwrap().0, Some(saved));
    assert!(!p.read_error);
}

#[test]
fn panel_widths_persist_and_restore_even_when_session_restore_is_disabled() {
    let parent = std::env::temp_dir().join(codenomad_client::http::client_id().unwrap());
    fs::create_dir(&parent).unwrap();
    let root = parent.join("rune");
    let owner = crate::platform::block_on(Store::open(root.clone())).unwrap();
    crate::platform::block_on(owner.set_restore_enabled(false)).unwrap();
    drop(owner);

    let mut writer = Persistence::new();
    start_and_wait(&mut writer, root.clone(), &Documents::default());
    let (_, _, _) = writer.poll_load().expect("profile load must succeed");
    assert!(!writer.restore_enabled);
    let expected = [Some(340), Some(582)];
    let (wake, save_finished) = completion_signal();
    writer.save_panel_widths(expected, wake);
    writer.flush_panel_widths(expected);
    drop(writer);

    let mut reader = Persistence::new();
    start_and_wait(&mut reader, root, &Documents::default());
    let (saved, widths, _) = reader.poll_load().expect("profile reopen must succeed");
    assert!(saved.is_none());
    assert_eq!(widths, expected);
    drop(reader);
    // The superseded save may still be cleaning up its temporary file after the flush.
    save_finished
        .recv_timeout(Duration::from_secs(3))
        .expect("background layout save must finish before deleting the profile");
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn panel_layout_takes_priority_over_state_json_when_restore_is_enabled() {
    let parent = std::env::temp_dir().join(codenomad_client::http::client_id().unwrap());
    fs::create_dir(&parent).unwrap();
    let root = parent.join("rune");
    let store = crate::platform::block_on(Store::open(root.clone())).unwrap();
    let snapshot = Snapshot {
        revision: 1,
        saved_at: 1,
        tabs: vec![super::super::Tab::Blank],
        active: Some(0),
        panel_widths: [Some(310), Some(340)],
        file_wrap: None,
    };
    crate::platform::block_on(store.save(super::super::encode(&snapshot).unwrap())).unwrap();
    drop(store);

    // Write a newer panel-layout.json right width (582) while state.json still holds 340.
    crate::workspace::panel_layout::save_native(&root, [None, Some(582)]);

    let mut reader = Persistence::new();
    start_and_wait(&mut reader, root, &Documents::default());
    let (saved, restored_widths, _) = reader.poll_load().expect("profile load must succeed");
    let saved = saved.expect("state.json snapshot must load when restore is enabled");
    assert_eq!(saved.panel_widths, [Some(310), Some(340)]);
    assert_eq!(restored_widths, [Some(310), Some(582)]);
    drop(reader);
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn write_failure_stays_dirty_without_automatic_retries() {
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/rune-state-tests");
    fs::create_dir_all(&parent).unwrap();
    let root = parent.join(codenomad_client::http::client_id().unwrap());
    fs::create_dir(&root).unwrap();
    let store = crate::platform::block_on(Store::open(root.join("rune"))).unwrap();
    fs::create_dir(root.join("rune/state.json")).unwrap();
    let snapshot = Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![super::super::Tab::Blank],
        active: Some(0),
    };
    store.stage(&super::super::encode(&snapshot).unwrap(), &[]);
    let mut persistence = Persistence::new();
    persistence.store = Some(store);
    let (wake, wakes, woken) = counted_wake_signal();
    let mut rt = rune::Runtime::new(
        (persistence, snapshot),
        |_, _| rune::el(),
        (100.0, 100.0),
        rune::Env::new(false, 1.0),
    );
    crate::files::test_http::wait_woken(
        &woken,
        Duration::from_secs(5),
        "save write failure",
        || {
            let wake = wake.clone();
            rt.update(move |(p, snapshot), tx| p.poll_save(snapshot, 1.0, tx, wake));
            rt.state.0.write_error && wakes.load(Ordering::SeqCst) == 1
        },
    );
    assert!(rt.state.0.write_error);
    assert_eq!(rt.state.0.saved, 0);
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    for _ in 0..10 {
        let wake = wake.clone();
        rt.update(move |(p, snapshot), tx| p.poll_save(snapshot, 2.0, tx, wake));
    }
    assert!(rt.state.0.saving.is_none());
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    fs::remove_dir(root.join("rune/state.json")).unwrap();
    rt.state.0.retry();
    crate::files::test_http::wait_woken(&woken, Duration::from_secs(5), "save retry", || {
        let wake = wake.clone();
        rt.update(move |(p, snapshot), tx| p.poll_save(snapshot, 3.0, tx, wake));
        rt.state.0.saved == 1 && wakes.load(Ordering::SeqCst) == 2
    });
    assert_eq!(rt.state.0.saved, 1);
    assert_eq!(wakes.load(Ordering::SeqCst), 2);
    drop(rt);
    fs::remove_dir_all(root).unwrap();
}

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> Self {
        let parent =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/rune-state-tests");
        fs::create_dir_all(&parent).unwrap();
        let root = parent.join(codenomad_client::http::client_id().unwrap());
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn superseded_save_leaves_the_new_draft_eligible_and_a_frozen_exit_unconfirmed() {
    let root = TempDir::new();
    let store = crate::platform::block_on(Store::open(root.0.join("rune"))).unwrap();
    let mut state = Persistence::new();
    state.store = Some(store.clone());
    let mut snapshot = Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![super::super::Tab::Blank],
        active: Some(0),
    };
    // The newer edit is already staged before the background writer takes its lock.
    store.stage(b"newer", &[]);
    let (wake, done) = completion_signal();
    state.start_save(&snapshot, wake);
    done.recv_timeout(Duration::from_secs(3)).unwrap();
    let mut rt = rune::Runtime::new(
        state,
        |_, _| rune::el(),
        (100.0, 100.0),
        rune::Env::new(false, 1.0),
    );
    rt.update(|p, tx| {
        assert!(p.poll_save_ready(1, 1.0, tx));
        assert!(p.poll_save_ready(2, 1.0, tx));
        assert_eq!(p.saved, 0);
    });
    snapshot.revision = 2;
    store.begin_startup_mutation();
    assert!(!rt.state.flush(&snapshot));
    assert_eq!(rt.state.saved, 0);
    assert!(crate::platform::block_on(store.load()).unwrap().is_none());
}

#[cfg(not(mobile))]
#[test]
fn a_profile_reset_timeout_keeps_exit_writes_blocked() {
    let mut state = Persistence::new();
    let documents = Documents::default();
    let mut outlines = Default::default();
    let (wake, _) = completion_signal();
    let (sender, reset) = bounded(1);
    state.begin_startup_mutation(1, 0, &documents, &mut outlines);
    state.resetting_profile = Some(reset);
    let timeout = Some(Duration::ZERO);
    assert!(!state.poll_profile_policy(2, 0, &documents, &mut outlines, wake, timeout));
    assert!(sender.is_closed());
    assert!(!state.flush_file_drafts(&documents));
    assert!(!state.flush(&crate::workspace::Ui::new().snapshot()));
}

#[cfg(not(mobile))]
#[test]
fn audit_host_final_policy_repair_reloads_before_blank_window_can_flush() {
    use crate::platform::{block_on, storage::windows};

    let root = TempDir::new();
    let profile = root.0.join("profile");
    let _window = windows::Window::open(profile.clone(), windows::Start::Ordinary)
        .unwrap()
        .unwrap();
    let store = block_on(Store::open_window(
        profile.clone(),
        profile.clone(),
        true,
        true,
    ))
    .unwrap();
    let snapshot = br#"{"version":1,"revision":7,"savedAt":42,"layout":{},"session":{"tabs":[{"kind":"blank"}],"activeTabIndex":0}}"#;
    let mut blank = decode(snapshot).unwrap();
    blank.revision = 8;
    block_on(store.save(snapshot.to_vec())).unwrap();
    let draft = br#"[["installation","/project","/project","note.rs",null,"unsaved",null]]"#;
    store.save_file_drafts(draft).unwrap();
    let marker = profile.join("restore-enabled.json");
    fs::write(&marker, b"{bad").unwrap();

    let mut state = Persistence::new();
    let (wake, done) = completion_signal();
    state.reload_from_store(store, wake.clone());
    done.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(state.poll_load().unwrap().2.is_err());
    let documents = Documents::default();
    documents.block_file_draft_updates(true);
    let mut outlines = Default::default();
    fs::write(marker, br#"{"restoreEnabled":true}"#).unwrap();
    state.profile_policy = Some(windows::policy(&profile).unwrap());
    assert!(state.poll_profile_policy(8, 0, &documents, &mut outlines, wake.clone(), None));
    if state.mutating {
        done.recv_timeout(Duration::from_secs(3)).unwrap();
        state.poll_profile_policy(8, 0, &documents, &mut outlines, wake, None);
    }
    assert!(!state.flush(&blank));
    assert!(documents.file_draft_updates_blocked());
    done.recv_timeout(Duration::from_secs(3)).unwrap();
    let (saved, _, drafts) = state.poll_load().unwrap();
    assert_eq!(saved.unwrap().revision, 7);
    assert_eq!(drafts.unwrap().unwrap(), draft);
}

#[test]
fn native_file_drafts_persist_asynchronously_without_exit_flush() {
    let root = TempDir::new();
    let store = crate::platform::block_on(Store::open(root.0.join("rune"))).unwrap();
    let documents = Documents::default();
    documents.insert_test_file_draft("src/lib.rs", "crash-safe draft");
    let expected = documents.file_draft_snapshot(0).unwrap().1;
    let mut persistence = Persistence::new();
    persistence.store = Some(store);
    let (wake, wakes, woken) = counted_wake_signal();
    let mut rt = rune::Runtime::new(
        (persistence, documents),
        |_, _| rune::el(),
        (100.0, 100.0),
        rune::Env::new(false, 1.0),
    );
    let initial_wake = wake.clone();
    rt.update(move |(p, docs), tx| p.poll_file_drafts(docs, 1.0, tx, initial_wake));
    assert!(rt.state.0.saving_file_drafts.is_none());
    assert_eq!(rt.state.0.saved_file_drafts, 0);
    assert!(!root.0.join("rune/workspace-file-drafts.json").exists());
    crate::files::test_http::wait_woken(
        &woken,
        Duration::from_secs(5),
        "initial file draft save",
        || {
            let wake = wake.clone();
            rt.update(move |(p, docs), tx| p.poll_file_drafts(docs, 1.25, tx, wake));
            rt.state.0.saved_file_drafts == 1 && wakes.load(Ordering::SeqCst) == 1
        },
    );
    assert_eq!(rt.state.0.saved_file_drafts, 1);
    assert!(!rt.state.0.file_draft_error);
    // Continuous edits every 0.1s still checkpoint at the 2.0s max-wait bound.
    let mut revision = 1u64;
    for step in 0..20 {
        let now = 5.0 + (step as f64) * 0.1;
        revision += 1;
        rt.state
            .1
            .insert_test_file_draft("src/lib.rs", &format!("typing-{revision}"));
        let wake = wake.clone();
        rt.update(move |(p, docs), tx| p.poll_file_drafts(docs, now, tx, wake));
        assert!(rt.state.0.saving_file_drafts.is_none());
    }
    let max_wait_expected = rt.state.1.file_draft_snapshot(1).unwrap().1;
    crate::files::test_http::wait_woken(
        &woken,
        Duration::from_secs(5),
        "max-wait file draft checkpoint",
        || {
            let wake = wake.clone();
            rt.update(move |(p, docs), tx| p.poll_file_drafts(docs, 7.0, tx, wake));
            rt.state.0.saved_file_drafts == revision && wakes.load(Ordering::SeqCst) == 2
        },
    );
    // Wait for the background worker to drop its Arc<Files> (releasing state.lock) before reopen.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while rt
        .state
        .0
        .store
        .as_ref()
        .is_some_and(|store| store.file_draft_worker_running() || store.files_refcount() > 1)
    {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
    // Drop without flush_file_drafts to verify drafts survive an abrupt exit.
    drop(rt);
    let loaded = crate::platform::block_on(async {
        let reopened = Store::open(root.0.join("rune")).await.unwrap();
        reopened.load_file_drafts().await.unwrap().unwrap()
    });
    assert_ne!(loaded, expected);
    assert_eq!(loaded, max_wait_expected);
    let hydrated = Documents::default();
    assert!(hydrated.hydrate_file_drafts(&loaded));
}

#[test]
fn native_file_draft_write_failure_stays_dirty_without_automatic_retries() {
    let root = TempDir::new();
    let store = crate::platform::block_on(Store::open(root.0.join("rune"))).unwrap();
    fs::create_dir(root.0.join("rune/workspace-file-drafts.json")).unwrap();
    let documents = Documents::default();
    documents.insert_test_file_draft("src/main.rs", "blocked draft");
    let expected = documents.file_draft_snapshot(0).unwrap().1;
    let mut persistence = Persistence::new();
    persistence.store = Some(store);
    let (wake, wakes, woken) = counted_wake_signal();
    let mut rt = rune::Runtime::new(
        (persistence, documents),
        |_, _| rune::el(),
        (100.0, 100.0),
        rune::Env::new(false, 1.0),
    );
    let first_wake = wake.clone();
    rt.update(move |(p, docs), tx| p.poll_file_drafts(docs, 1.0, tx, first_wake));
    crate::files::test_http::wait_woken(
        &woken,
        Duration::from_secs(5),
        "first file draft write failure",
        || {
            let wake = wake.clone();
            rt.update(move |(p, docs), tx| p.poll_file_drafts(docs, 1.25, tx, wake));
            rt.state.0.file_draft_error && wakes.load(Ordering::SeqCst) == 1
        },
    );
    assert!(rt.state.0.file_draft_error);
    assert_eq!(rt.state.0.saved_file_drafts, 0);
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    // Retry recovers the exact failed revision without needing a new edit.
    fs::remove_dir(root.0.join("rune/workspace-file-drafts.json")).unwrap();
    rt.state.0.retry();
    assert!(rt.state.0.file_draft_error);
    crate::files::test_http::wait_woken(
        &woken,
        Duration::from_secs(5),
        "first file draft retry",
        || {
            let wake = wake.clone();
            rt.update(move |(p, docs), tx| p.poll_file_drafts(docs, 2.0, tx, wake));
            rt.state.0.saved_file_drafts == 1 && wakes.load(Ordering::SeqCst) == 2
        },
    );
    assert!(!rt.state.0.file_draft_error);
    assert_eq!(rt.state.0.saved_file_drafts, 1);
    // A second failure followed by a new edit past both debounce and max-wait does not
    // trigger automatic retries while file_draft_error is active.
    fs::remove_file(root.0.join("rune/workspace-file-drafts.json")).unwrap();
    fs::create_dir(root.0.join("rune/workspace-file-drafts.json")).unwrap();
    rt.state
        .1
        .insert_test_file_draft("src/main.rs", "blocked second revision");
    let second_wake = wake.clone();
    rt.update(move |(p, docs), tx| p.poll_file_drafts(docs, 3.0, tx, second_wake));
    crate::files::test_http::wait_woken(
        &woken,
        Duration::from_secs(5),
        "second file draft write failure",
        || {
            let wake = wake.clone();
            rt.update(move |(p, docs), tx| p.poll_file_drafts(docs, 3.25, tx, wake));
            rt.state.0.file_draft_error && wakes.load(Ordering::SeqCst) == 3
        },
    );
    rt.state
        .1
        .insert_test_file_draft("src/main.rs", "edited after failure");
    let after_failure_wake = wake.clone();
    rt.update(move |(p, docs), tx| p.poll_file_drafts(docs, 4.0, tx, after_failure_wake));
    for _ in 0..10 {
        let wake = wake.clone();
        rt.update(move |(p, docs), tx| p.poll_file_drafts(docs, 6.5, tx, wake));
    }
    assert!(rt.state.0.saving_file_drafts.is_none());
    assert_eq!(wakes.load(Ordering::SeqCst), 3);
    fs::remove_dir(root.0.join("rune/workspace-file-drafts.json")).unwrap();
    rt.state.0.retry();
    assert!(rt.state.0.file_draft_error);
    crate::files::test_http::wait_woken(
        &woken,
        Duration::from_secs(5),
        "second file draft retry",
        || {
            let wake = wake.clone();
            rt.update(move |(p, docs), tx| p.poll_file_drafts(docs, 7.0, tx, wake));
            rt.state.0.saved_file_drafts == 3 && wakes.load(Ordering::SeqCst) == 4
        },
    );
    assert!(!rt.state.0.file_draft_error);
    assert_eq!(rt.state.0.saved_file_drafts, 3);
    // A Retry clicked while a failing write is still queued triggers a fresh write on the next poll.
    let (stale_tx, stale_rx) = bounded(1);
    stale_tx.try_send((4, false)).unwrap();
    rt.state.0.saving_file_drafts = Some((4, stale_rx));
    rt.state
        .1
        .insert_test_file_draft("src/main.rs", "retried after in-flight failure");
    rt.state.0.retry();
    crate::files::test_http::wait_woken(
        &woken,
        Duration::from_secs(5),
        "file draft retry after queued failure",
        || {
            let wake = wake.clone();
            rt.update(move |(p, docs), tx| p.poll_file_drafts(docs, 8.0, tx, wake));
            rt.state.0.saved_file_drafts == 4 && wakes.load(Ordering::SeqCst) == 5
        },
    );
    assert!(!rt.state.0.file_draft_error);
    // Fifth edit flushed synchronously on exit.
    rt.state
        .1
        .insert_test_file_draft("src/main.rs", "flushed on exit");
    assert!(rt.state.0.flush_file_drafts(&rt.state.1));
    assert_eq!(rt.state.0.saved_file_drafts, 5);
    assert!(!rt.state.0.file_draft_error);
    // Even after repeated Retry clicks while an actual background save of the current
    // revision is in flight, flush_file_drafts awaits that real save without rewriting.
    let writes_before_inflight = rt.state.0.store.as_ref().unwrap().file_draft_write_count();
    rt.state
        .1
        .insert_test_file_draft("src/main.rs", "confirmed by real in-flight save");
    let inflight_expected = rt.state.1.file_draft_snapshot(5).unwrap().1;
    let lock_store = rt.state.0.store.clone().unwrap();
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let blocker = std::thread::spawn(move || {
        let _guard = lock_store.lock_file_drafts();
        let _ = locked_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(15));
    });
    locked_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    let wake_six = wake.clone();
    rt.update(move |(p, docs), tx| p.poll_file_drafts(docs, 9.0, tx, wake_six));
    let wake_six_due = wake.clone();
    rt.update(move |(p, docs), tx| p.poll_file_drafts(docs, 9.25, tx, wake_six_due));
    assert!(rt.state.0.saving_file_drafts.is_some());
    rt.state.0.retry();
    rt.state.0.retry();
    release_tx.send(()).unwrap();
    assert!(rt.state.0.flush_file_drafts(&rt.state.1));
    blocker.join().unwrap();
    assert_eq!(rt.state.0.saved_file_drafts, 6);
    assert!(!rt.state.0.file_draft_error);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while wakes.load(Ordering::SeqCst) < 6
        || rt
            .state
            .0
            .store
            .as_ref()
            .is_some_and(|store| store.file_draft_worker_running() || store.files_refcount() > 1)
    {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(wakes.load(Ordering::SeqCst), 6);
    assert_eq!(
        rt.state.0.store.as_ref().unwrap().file_draft_write_count(),
        writes_before_inflight + 1
    );
    drop(rt);
    let loaded = crate::platform::block_on(async {
        let reopened = Store::open(root.0.join("rune")).await.unwrap();
        reopened.load_file_drafts().await.unwrap().unwrap()
    });
    assert_ne!(loaded, expected);
    assert_eq!(loaded, inflight_expected);
}

use crate::platform::storage::{
    RestoreMode, WebDepartInput, depart_web_state,
    tests::{MemoryWebStorage, test_web_keys},
};

#[test]
fn web_pagehide_keeps_records_when_session_storage_quota_fails_after_clear() {
    let drafts = br#"[{"path":"src/lib.rs","text":"unsaved"}]"#;

    // After Web Clear (snapshot suppressed), a sessionStorage quota failure while persisting
    // pending file drafts must refuse to release server workspace records.
    let mut quota_store = MemoryWebStorage::default();
    quota_store.fail_keys.insert("file-drafts".to_owned());
    let release = depart_web_state(
        &mut quota_store,
        WebDepartInput {
            retain_records: false,
            frozen: false,
            restore: RestoreMode::Enabled,
            snapshot_suppressed: true,
            snapshot: Some(b""),
            pending_file_drafts: Some(Some(drafts)),
            max_file_draft_bytes: 256 * 1024,
            keys: test_web_keys(),
        },
    );
    assert!(!release);
    assert!(quota_store.items.is_empty());

    // Oversized pending drafts, invalid UTF-8, or a contested borrow after Clear also retain records.
    let mut oversized_store = MemoryWebStorage::default();
    assert!(!depart_web_state(
        &mut oversized_store,
        WebDepartInput {
            retain_records: false,
            frozen: false,
            restore: RestoreMode::Enabled,
            snapshot_suppressed: true,
            snapshot: Some(b""),
            pending_file_drafts: Some(Some(drafts)),
            max_file_draft_bytes: 4,
            keys: test_web_keys(),
        },
    ));
    assert!(oversized_store.items.is_empty());

    let mut invalid_utf8_store = MemoryWebStorage::default();
    assert!(!depart_web_state(
        &mut invalid_utf8_store,
        WebDepartInput {
            retain_records: false,
            frozen: false,
            restore: RestoreMode::Enabled,
            snapshot_suppressed: true,
            snapshot: Some(b""),
            pending_file_drafts: Some(Some(&[0xff, 0xfe])),
            max_file_draft_bytes: 256 * 1024,
            keys: test_web_keys(),
        },
    ));
    assert!(invalid_utf8_store.items.is_empty());

    let mut borrow_failed_store = MemoryWebStorage::default();
    assert!(!depart_web_state(
        &mut borrow_failed_store,
        WebDepartInput {
            retain_records: false,
            frozen: false,
            restore: RestoreMode::Enabled,
            snapshot_suppressed: true,
            snapshot: Some(b""),
            pending_file_drafts: None,
            max_file_draft_bytes: 256 * 1024,
            keys: test_web_keys(),
        },
    ));
    assert!(borrow_failed_store.items.is_empty());

    // Once sessionStorage accepts the pending file drafts after Clear, records may be released.
    let mut ok_clear_store = MemoryWebStorage::default();
    assert!(depart_web_state(
        &mut ok_clear_store,
        WebDepartInput {
            retain_records: false,
            frozen: false,
            restore: RestoreMode::Enabled,
            snapshot_suppressed: true,
            snapshot: Some(b""),
            pending_file_drafts: Some(Some(drafts)),
            max_file_draft_bytes: 256 * 1024,
            keys: test_web_keys(),
        },
    ));
    assert_eq!(
        ok_clear_store.items.get("file-drafts").map(String::as_str),
        Some(std::str::from_utf8(drafts).unwrap())
    );
    assert!(!ok_clear_store.items.contains_key("state"));
    assert!(!ok_clear_store.items.contains_key("released"));

    // On a normal (unsuppressed) departure, failing to persist pending drafts also prevents
    // marking records released even if the workspace snapshot itself fits.
    let mut normal_quota_store = MemoryWebStorage::default();
    normal_quota_store
        .fail_keys
        .insert("file-drafts".to_owned());
    assert!(!depart_web_state(
        &mut normal_quota_store,
        WebDepartInput {
            retain_records: false,
            frozen: false,
            restore: RestoreMode::Enabled,
            snapshot_suppressed: false,
            snapshot: Some(br#"{"tabs":[]}"#),
            pending_file_drafts: Some(Some(drafts)),
            max_file_draft_bytes: 256 * 1024,
            keys: test_web_keys(),
        },
    ));
    assert_eq!(
        normal_quota_store.items.get("state").map(String::as_str),
        Some(r#"{"tabs":[]}"#)
    );
    assert!(!normal_quota_store.items.contains_key("released"));

    // When both drafts and snapshot persist on normal departure, RELEASED is set and records release.
    let mut normal_ok_store = MemoryWebStorage::default();
    assert!(depart_web_state(
        &mut normal_ok_store,
        WebDepartInput {
            retain_records: false,
            frozen: false,
            restore: RestoreMode::Enabled,
            snapshot_suppressed: false,
            snapshot: Some(br#"{"tabs":[]}"#),
            pending_file_drafts: Some(Some(drafts)),
            max_file_draft_bytes: 256 * 1024,
            keys: test_web_keys(),
        },
    ));
    assert_eq!(
        normal_ok_store.items.get("released").map(String::as_str),
        Some("1")
    );

    // A partial checkpoint still saves recoverable data, without marking the records released.
    let mut partial = MemoryWebStorage::default();
    assert!(!depart_web_state(
        &mut partial,
        WebDepartInput {
            retain_records: true,
            frozen: false,
            restore: RestoreMode::Enabled,
            snapshot_suppressed: false,
            snapshot: Some(b"recoverable"),
            pending_file_drafts: Some(None),
            max_file_draft_bytes: 256 * 1024,
            keys: test_web_keys(),
        },
    ));
    assert_eq!(partial.items["state"], "recoverable");
    assert!(!partial.items.contains_key("released"));

    // Frozen or Unknown restore keeps records without touching storage; Disabled releases cleanly.
    let mut frozen_store = MemoryWebStorage::default();
    assert!(!depart_web_state(
        &mut frozen_store,
        WebDepartInput {
            retain_records: false,
            frozen: true,
            restore: RestoreMode::Enabled,
            snapshot_suppressed: true,
            snapshot: Some(b""),
            pending_file_drafts: Some(Some(drafts)),
            max_file_draft_bytes: 256 * 1024,
            keys: test_web_keys(),
        },
    ));
    assert!(frozen_store.items.is_empty());

    let mut disabled_store = MemoryWebStorage::default();
    assert!(depart_web_state(
        &mut disabled_store,
        WebDepartInput {
            retain_records: false,
            frozen: false,
            restore: RestoreMode::Disabled,
            snapshot_suppressed: false,
            snapshot: Some(br#"{"tabs":[]}"#),
            pending_file_drafts: Some(Some(drafts)),
            max_file_draft_bytes: 256 * 1024,
            keys: test_web_keys(),
        },
    ));
    assert!(disabled_store.items.is_empty());
}

#[test]
fn unbacked_native_window_surfaces_save_warning_and_refuses_silent_flush() {
    let mut state = crate::init();
    state.screen =
        crate::Screen::Launcher(Box::new(crate::launcher::Launcher::new(Arc::new(|| {}))));
    let backend = crate::backend::Backend {
        client: codenomad_client::http::Http::new().unwrap(),
        base: "http://127.0.0.1:43210/".into(),
        workspace: String::new(),
        session: String::new(),
        client_id: "attached-window".into(),
        session_directory: None,
        fresh_mode: false,
    };
    {
        let launcher = state.screen.launcher_mut().unwrap();
        launcher.connection = Some(backend);
        #[cfg(not(mobile))]
        launcher.set_fixture_host(crate::platform::LocalHost::attached(None));
    }
    state.workspace = Some(crate::workspace::Ui::new());
    crate::workspace::connected(&mut state);

    assert_eq!(
        crate::workspace::status(&state),
        Some("rune.save_error"),
        "unbacked native window must warn that tabs and drafts are not saved"
    );
    assert!(
        !state.documents.file_draft_updates_blocked(),
        "unbacked native window must keep tracking live file drafts for closing recovery"
    );
    let ui = state.workspace.as_mut().unwrap();
    assert!(!ui.can_retry_persistence());
    let snapshot = ui.snapshot();
    assert!(
        !ui.persistence.flush(&snapshot),
        "flush without a backing store must never report success"
    );
    // Retrying does not clear the warning while no backing store exists.
    ui.persistence.retry();
    assert_eq!(crate::workspace::status(&state), Some("rune.save_error"));
}

#[test]
fn ephemeral_owned_trial_server_does_not_surface_false_save_warning() {
    let mut state = crate::init();
    state.screen =
        crate::Screen::Launcher(Box::new(crate::launcher::Launcher::new(Arc::new(|| {}))));
    let backend = crate::backend::Backend {
        client: codenomad_client::http::Http::new().unwrap(),
        base: "http://127.0.0.1:43211/".into(),
        workspace: String::new(),
        session: String::new(),
        client_id: "trial-window".into(),
        session_directory: None,
        fresh_mode: false,
    };
    {
        let launcher = state.screen.launcher_mut().unwrap();
        launcher.connection = Some(backend);
        // Ephemeral trial host: owned server with no state directory.
        launcher.set_fixture_host(crate::platform::LocalHost::fixture(|| {
            crate::platform::ManagedRenewal::Denied
        }));
    }
    state.workspace = Some(crate::workspace::Ui::new());
    crate::workspace::connected(&mut state);

    assert_eq!(
        crate::workspace::status(&state),
        None,
        "ephemeral trial host must not raise a false save warning"
    );
    let ui = state.workspace.as_mut().unwrap();
    let snapshot = ui.snapshot();
    assert!(
        ui.persistence.flush(&snapshot),
        "ephemeral trial host still releases workspace records on close"
    );
}

#[test]
fn equal_revision_post_publish_supersession_keeps_newer_state_eligible_and_flush_clears_stale_saving()
 {
    let root = TempDir::new();
    let store = crate::platform::block_on(Store::open(root.0.join("rune"))).unwrap();
    let mut state = Persistence::new();
    state.store = Some(store.clone());
    let snapshot = Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![super::super::Tab::Blank],
        active: Some(0),
    };
    let (wake, done) = completion_signal();
    state.start_save(&snapshot, wake.clone());
    done.recv_timeout(Duration::from_secs(3)).unwrap();
    // An equal-revision state change (e.g. stashing a temporary tab) bumps staged_seq
    // after disk publication and before poll_save_ready drains the finished save.
    store.stage_pending();
    let mut rt = rune::Runtime::new(
        state,
        |_, _| rune::el(),
        (100.0, 100.0),
        rune::Env::new(false, 1.0),
    );
    rt.update(|p, tx| {
        assert!(
            p.poll_save_ready(1, 1.0, tx),
            "equal-revision supersession before poll must keep revision 1 eligible to save"
        );
        assert_eq!(p.saved, 0);
        assert!(!p.write_error);
    });
    rt.state.start_save(&snapshot, wake);
    done.recv_timeout(Duration::from_secs(3)).unwrap();
    rt.update(|p, tx| {
        assert!(!p.poll_save_ready(1, 1.0, tx));
        assert_eq!(p.saved, 1);
        assert!(!p.write_error);
    });
    // A stale pre-flush error sitting in `saving` is cleared when `flush` succeeds.
    let (err_tx, err_rx) = bounded(1);
    err_tx
        .try_send((1, Err("stale pre-flush failure".into())))
        .unwrap();
    rt.state.saving = Some((store.stage_seq(), err_rx));
    let rev2 = Snapshot {
        revision: 2,
        ..snapshot
    };
    assert!(rt.state.flush(&rev2));
    assert!(rt.state.saving.is_none());
    assert_eq!(rt.state.saved, 2);
    assert!(!rt.state.write_error);
    rt.update(|p, tx| {
        assert!(!p.poll_save_ready(2, 1.0, tx));
        assert!(!p.write_error);
    });
}
