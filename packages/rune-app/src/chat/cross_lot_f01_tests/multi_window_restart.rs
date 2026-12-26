//! Scenario 2 (C03 + C05 + C06): second-window edits/policy changes, multi-window
//! synchronization, and restart restoration of text, attachments, preferences, and reading state.

use std::{
    fs,
    path::PathBuf,
    sync::{Arc, mpsc},
    time::Duration,
};

use codenomad_client::prompt_history;
use rune::{Tx, edit::TextEdit};

use super::{sample_device_attachment, sample_rows};
use crate::{
    Phase,
    backend::Backend,
    catalog::Project,
    chat::{reader::Reader, reading::Bookmark},
    platform::{
        block_on,
        storage::{
            Store, draft_payloads,
            windows::{Start, Window, policy, policy_stamp},
        },
    },
};

struct TempProfile(PathBuf);

impl TempProfile {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "rune-f01-mw-{}",
            codenomad_client::http::client_id().unwrap()
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn open_window(&self, start: Start<'_>) -> Window {
        Window::open(self.0.clone(), start).unwrap().unwrap()
    }

    async fn open_store(window: &Window) -> Store {
        Store::open_window(
            window.storage.clone(),
            window.profile.clone(),
            window.leads_profile,
            window.is_main(),
        )
        .await
        .unwrap()
    }
}

impl Drop for TempProfile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn completion_signal() -> (rune::Waker, mpsc::Receiver<()>) {
    let (tx, rx) = mpsc::channel();
    let wake: rune::Waker = Arc::new(move || {
        let _ = tx.send(());
    });
    (wake, rx)
}

#[test]
fn second_window_clear_policy_forgets_sibling_transcript_cache_and_warm_preview() {
    let profile = TempProfile::new();
    let main_win = profile.open_window(Start::Ordinary);
    let sibling_win = profile.open_window(Start::New);

    let (owner_store, sibling_store) = block_on(async {
        (
            TempProfile::open_store(&main_win).await,
            TempProfile::open_store(&sibling_win).await,
        )
    });

    // Sibling window holds warm transcript snapshots and a pending warm preview.
    let mut sibling = crate::init();
    let (wake, done) = completion_signal();
    sibling.wake = wake;
    crate::gallery::shell::fixture(&mut sibling);
    let mut ui = crate::workspace::Ui::new();
    ui.fixture_ready();
    ui.fixture_store(sibling_store);
    sibling.workspace = Some(ui);
    sibling.preview.sessions.insert(
        crate::preview::PreviewKey::new("tab-0", "ses_closed"),
        crate::preview::SessionPreview::new("https://example.test/closed".into(), false),
    );

    let rows = sample_rows("cached", 4);
    sibling
        .session_snapshots
        .fixture_save_warm("owned", "ses-a", &rows);
    assert!(sibling.session_snapshots.retained_bytes() > 0);

    // Main window (Window 2) executes Clear startup state and changes the profile policy stamp.
    let stamp_before = policy_stamp(&profile.0);
    block_on(async {
        owner_store.begin_startup_mutation();
        let cleared = owner_store.clear_startup_state().await.unwrap();
        assert!(cleared.all_ok());
    });
    let stamp_after = policy_stamp(&profile.0);
    assert_ne!(stamp_before, stamp_after);

    // Deliver the updated profile policy to the sibling window and drive workspace::poll deterministically.
    let next_policy = policy(&profile.0).unwrap();
    crate::workspace::profile_policy_changed(&mut sibling, next_policy);
    let mut tx = Tx::default();
    assert!(crate::workspace::poll(&mut sibling, 1.0, &mut tx));
    assert!(
        !sibling
            .workspace
            .as_ref()
            .unwrap()
            .transcript_cache_readable()
    );
    while !sibling
        .workspace
        .as_ref()
        .unwrap()
        .transcript_cache_readable()
    {
        done.recv_timeout(Duration::from_secs(3))
            .expect("sibling profile policy clear completed");
        let _ = crate::workspace::poll(&mut sibling, 2.0, &mut tx);
    }

    // Sibling window must have purged its in-memory transcript cache and any pending warm preview.
    assert_eq!(sibling.session_snapshots.retained_bytes(), 0);
    assert!(crate::launcher::pending_warm_preview(&sibling).is_none());
    assert!(crate::preview::persistence::snapshot_entries(&sibling.preview).is_empty());
}

fn chat_window(window: &Window) -> crate::State {
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    s.show_chat();
    let mut ui = crate::workspace::Ui::new();
    ui.fixture_ready();
    ui.fixture_store(block_on(TempProfile::open_store(window)));
    s.workspace = Some(ui);
    let project = Project {
        id: "proj-mw".into(),
        path: "/repo-mw".into(),
        temporary: false,
    };
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = project.id.clone();
    backend.session = "ses-mw".into();
    crate::workspace::opened(&mut s, &project);
    crate::workspace::bound(&mut s, &backend);
    s
}

fn assert_reopened_draft(window: &Window, text: &str) {
    let store = block_on(TempProfile::open_store(window));
    let saved = block_on(store.load_draft_snapshot::<crate::workspace::Snapshot>())
        .unwrap()
        .unwrap();
    let crate::workspace::Tab::Workspace(tab) = &saved.tabs[0] else {
        panic!("expected restored workspace");
    };
    assert_eq!(tab.drafts["ses-mw"], text);
}

#[test]
fn a_delayed_disabled_notification_cannot_erase_the_reenabled_windows_draft() {
    let profile = TempProfile::new();
    let main = profile.open_window(Start::Ordinary);
    let mut s = chat_window(&main);
    let mut tx = Tx::default();
    let (wake, done) = completion_signal();
    s.wake = wake;
    for enabled in [false, true] {
        let ui = s.workspace.as_mut().unwrap();
        let store = ui.persistence_store().unwrap();
        ui.begin_startup_mutation(0, &s.documents, &mut s.saved_outlines, None);
        assert!(block_on(store.set_restore_enabled(enabled)).unwrap());
        if enabled {
            // The watcher sampled the new generation before the marker was enabled.
            let mut intermediate = policy(&profile.0).unwrap();
            intermediate.enabled = false;
            ui.profile_policy_changed(intermediate);
        }
        ui.apply_restore_enabled(
            enabled,
            &s.documents,
            &mut s.saved_outlines,
            s.wake.clone(),
            None,
        );
        if !enabled {
            s.draft = TextEdit::new("while disabled");
            crate::workspace::capture(&mut s);
        }
    }
    crate::workspace::poll(&mut s, 1.0, &mut tx);
    crate::workspace::profile_policy_changed(&mut s, policy(&profile.0).unwrap());
    while !s.workspace.as_ref().unwrap().transcript_cache_readable() {
        done.recv_timeout(Duration::from_secs(30)).unwrap();
        crate::workspace::poll(&mut s, 1.0, &mut tx);
    }
    let store = s.workspace.as_ref().unwrap().persistence_store().unwrap();
    crate::lifecycle::close_previews(&mut s);
    crate::workspace::finish(&mut s, &mut tx);
    drop(s);
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while store.files_refcount() > 1 {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    drop((store, main));
    assert_reopened_draft(&profile.open_window(Start::Ordinary), "while disabled");
}

#[test]
fn quitting_during_a_sibling_clear_restores_only_a_newer_workspace_revision() {
    for edit_during_clear in [false, true] {
        let profile = TempProfile::new();
        let main = profile.open_window(Start::Ordinary);
        let other = profile.open_window(Start::New);
        let owner = block_on(TempProfile::open_store(&main));
        let mut s = chat_window(&other);
        s.draft = TextEdit::new("before clear");
        crate::workspace::capture(&mut s);

        assert!(block_on(owner.clear_startup_state()).unwrap().all_ok());
        crate::workspace::profile_policy_changed(&mut s, policy(&profile.0).unwrap());
        let mut tx = Tx::default();
        crate::workspace::poll(&mut s, 1.0, &mut tx);
        assert!(!s.workspace.as_ref().unwrap().transcript_cache_readable());
        if edit_during_clear {
            s.draft = TextEdit::new("edited during clear");
            crate::workspace::capture(&mut s);
        }
        // Quit before another UI poll can consume the result.
        crate::lifecycle::close_previews(&mut s);
        crate::workspace::finish(&mut s, &mut tx);
        drop((s, owner, other, main));

        let main = profile.open_window(Start::Ordinary);
        if !edit_during_clear {
            assert!(main.children.is_empty());
            continue;
        }
        assert_eq!(main.children.len(), 1);
        let args = [main.child_arg(&main.children[0])];
        let other = profile.open_window(Start::from_args(&args).unwrap());
        assert_reopened_draft(&other, "edited during clear");
    }
}

fn settle_policy(s: &mut crate::State, done: &mpsc::Receiver<()>, tx: &mut Tx) {
    crate::workspace::poll(s, 1.0, tx);
    while !s.workspace.as_ref().unwrap().transcript_cache_readable() {
        done.recv_timeout(Duration::from_secs(30)).unwrap();
        crate::workspace::poll(s, 1.0, tx);
    }
}

#[test]
fn turning_restore_back_on_keeps_a_siblings_unchanged_draft_until_an_explicit_clear() {
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Clear {
        Never,
        AfterReactivation,
        BeforeItsResultIsRead,
    }
    for (sees_disable, clear) in [
        (true, Clear::Never),
        (false, Clear::Never),
        (true, Clear::AfterReactivation),
        (true, Clear::BeforeItsResultIsRead),
    ] {
        let profile = TempProfile::new();
        let main = profile.open_window(Start::Ordinary);
        let other = profile.open_window(Start::New);
        let owner = block_on(TempProfile::open_store(&main));
        let mut s = chat_window(&other);
        let (wake, done) = completion_signal();
        s.wake = wake;
        let mut tx = Tx::default();
        s.draft = TextEdit::new("unchanged");
        crate::workspace::capture(&mut s);

        assert!(block_on(owner.set_restore_enabled(false)).unwrap());
        if sees_disable {
            crate::workspace::profile_policy_changed(&mut s, policy(&profile.0).unwrap());
            settle_policy(&mut s, &done, &mut tx);
            assert!(!s.workspace.as_ref().unwrap().restore_enabled());
        }
        assert!(block_on(owner.set_restore_enabled(true)).unwrap());
        crate::workspace::profile_policy_changed(&mut s, policy(&profile.0).unwrap());
        if clear == Clear::BeforeItsResultIsRead {
            crate::workspace::poll(&mut s, 1.0, &mut tx);
            done.recv_timeout(Duration::from_secs(30)).unwrap();
        } else {
            settle_policy(&mut s, &done, &mut tx);
            assert!(s.workspace.as_ref().unwrap().restore_enabled());
        }
        if clear != Clear::Never {
            assert!(block_on(owner.clear_startup_state()).unwrap().all_ok());
            crate::workspace::profile_policy_changed(&mut s, policy(&profile.0).unwrap());
            settle_policy(&mut s, &done, &mut tx);
        }
        crate::lifecycle::close_previews(&mut s);
        crate::workspace::finish(&mut s, &mut tx);
        drop((s, owner, other, main));

        let main = profile.open_window(Start::Ordinary);
        let kept = clear == Clear::Never;
        assert_eq!(
            main.children.len(),
            usize::from(kept),
            "{sees_disable} {clear:?}"
        );
        if kept {
            let args = [main.child_arg(&main.children[0])];
            let other = profile.open_window(Start::from_args(&args).unwrap());
            assert_reopened_draft(&other, "unchanged");
        }
    }
}

#[test]
fn retry_after_a_failed_clear_keeps_text_typed_since_that_clear() {
    let profile = TempProfile::new();
    let main = profile.open_window(Start::Ordinary);
    let other = profile.open_window(Start::New);
    let owner = block_on(TempProfile::open_store(&main));
    let mut s = chat_window(&other);
    let (wake, done) = completion_signal();
    s.wake = wake;
    let mut tx = Tx::default();
    s.documents.insert_test_file_draft("a.rs", "v1");

    assert!(block_on(owner.clear_startup_state()).unwrap().all_ok());
    let observed = policy(&profile.0).unwrap();
    let marker = profile.0.join("restore-enabled.json");
    fs::write(&marker, b"{bad").unwrap();
    crate::workspace::profile_policy_changed(&mut s, observed);
    settle_policy(&mut s, &done, &mut tx);
    assert!(!s.workspace.as_ref().unwrap().restore_enabled());

    s.documents.insert_test_file_draft("a.rs", "v2");
    s.draft = TextEdit::new("typed before retry");
    crate::workspace::capture(&mut s);

    // Back to the state the watcher already reported: only Retry can apply it.
    fs::remove_file(&marker).unwrap();
    crate::workspace::retry(&mut s, &mut tx);
    while !s.workspace.as_ref().unwrap().restore_enabled() {
        done.recv_timeout(Duration::from_secs(30)).unwrap();
        crate::workspace::poll(&mut s, 1.0, &mut tx);
    }
    crate::lifecycle::close_previews(&mut s);
    crate::workspace::finish(&mut s, &mut tx);
    drop((s, owner, other, main));

    let main = profile.open_window(Start::Ordinary);
    let args = [main.child_arg(&main.children[0])];
    let other = profile.open_window(Start::from_args(&args).unwrap());
    assert_reopened_draft(&other, "typed before retry");
    let store = block_on(TempProfile::open_store(&other));
    let files = block_on(store.load_file_drafts()).unwrap().unwrap();
    let files = String::from_utf8(files).unwrap();
    assert!(files.contains("\"v2\"") && !files.contains("\"v1\""));
}

#[test]
fn turning_restore_on_after_an_unfinished_clear_saves_the_unchanged_content() {
    let profile = TempProfile::new();
    let main = profile.open_window(Start::Ordinary);
    let other = profile.open_window(Start::New);
    let owner = block_on(TempProfile::open_store(&main));
    let mut s = chat_window(&other);
    let (wake, done) = completion_signal();
    s.wake = wake;
    let mut tx = Tx::default();
    s.documents.insert_test_file_draft("a.rs", "open file");
    s.draft = TextEdit::new("unchanged");
    crate::workspace::capture(&mut s);

    assert!(block_on(owner.set_restore_enabled(false)).unwrap());
    let undeletable = other.storage.join("workspace-file-drafts.json");
    fs::create_dir(&undeletable).unwrap();
    crate::workspace::profile_policy_changed(&mut s, policy(&profile.0).unwrap());
    settle_policy(&mut s, &done, &mut tx);
    assert!(!s.workspace.as_ref().unwrap().restore_enabled());

    fs::remove_dir(&undeletable).unwrap();
    drop((owner, main));
    turn_restore_on(&mut s);
    settle_reload(&mut s, &done, &mut tx);
    crate::workspace::profile_policy_changed(&mut s, policy(&profile.0).unwrap());
    settle_policy(&mut s, &done, &mut tx);
    assert!(s.workspace.as_ref().unwrap().restore_enabled());
    crate::lifecycle::close_previews(&mut s);
    crate::workspace::finish(&mut s, &mut tx);
    drop((s, other));

    let main = profile.open_window(Start::Ordinary);
    let args = [main.child_arg(&main.children[0])];
    let other = profile.open_window(Start::from_args(&args).unwrap());
    assert_reopened_draft(&other, "unchanged");
    let store = block_on(TempProfile::open_store(&other));
    let files = block_on(store.load_file_drafts()).unwrap().unwrap();
    assert!(String::from_utf8(files).unwrap().contains("open file"));
}

/// Uses the Settings switch from the only window left, which then owns the preference.
fn turn_restore_on(s: &mut crate::State) {
    let ui = s.workspace.as_mut().unwrap();
    let store = ui.persistence_store().unwrap();
    store.refresh_profile_control();
    ui.begin_startup_mutation(0, &s.documents, &mut s.saved_outlines, None);
    assert!(block_on(store.set_restore_enabled(true)).unwrap());
    ui.apply_restore_enabled(
        true,
        &s.documents,
        &mut s.saved_outlines,
        s.wake.clone(),
        None,
    );
}

/// The switch shows as on before the reload that unblocks file drafts has finished.
fn settle_reload(s: &mut crate::State, done: &mpsc::Receiver<()>, tx: &mut Tx) {
    crate::workspace::poll(s, 1.0, tx);
    while !s.workspace.as_ref().unwrap().restore_enabled()
        || s.documents.file_draft_updates_blocked()
    {
        done.recv_timeout(Duration::from_secs(30)).unwrap();
        crate::workspace::poll(s, 1.0, tx);
    }
}

#[test]
fn a_failed_reactivation_saves_the_unchanged_draft_once_it_applies() {
    enum Recovery {
        Retry,
        // Focusing the window delivers the policy again.
        Notified,
        // Writes the preference the watcher already reported, so nothing is delivered.
        SettingsSwitch,
    }
    for recovery in [
        Recovery::Retry,
        Recovery::Notified,
        Recovery::SettingsSwitch,
    ] {
        let profile = TempProfile::new();
        let main = profile.open_window(Start::Ordinary);
        let other = profile.open_window(Start::New);
        let owner = block_on(TempProfile::open_store(&main));
        let mut s = chat_window(&other);
        let (wake, done) = completion_signal();
        s.wake = wake;
        let mut tx = Tx::default();
        s.draft = TextEdit::new("unchanged");
        crate::workspace::capture(&mut s);

        assert!(block_on(owner.set_restore_enabled(false)).unwrap());
        assert!(block_on(owner.set_restore_enabled(true)).unwrap());
        let reactivated = policy(&profile.0).unwrap();
        let marker = profile.0.join("restore-enabled.json");
        let enabled = fs::read(&marker).unwrap();
        // The window accepts the new generation before the preference is turned on.
        fs::write(&marker, br#"{"restoreEnabled":false}"#).unwrap();
        crate::workspace::profile_policy_changed(&mut s, policy(&profile.0).unwrap());
        settle_policy(&mut s, &done, &mut tx);
        fs::write(&marker, b"{bad").unwrap();
        crate::workspace::profile_policy_changed(&mut s, reactivated.clone());
        settle_policy(&mut s, &done, &mut tx);
        assert!(!s.workspace.as_ref().unwrap().restore_enabled());

        let mut lead = Some((owner, main));
        match recovery {
            Recovery::Retry => {
                fs::write(&marker, enabled).unwrap();
                crate::workspace::retry(&mut s, &mut tx);
            }
            Recovery::Notified => {
                fs::write(&marker, enabled).unwrap();
                crate::workspace::profile_policy_changed(&mut s, reactivated);
            }
            Recovery::SettingsSwitch => {
                // The remaining window takes over the preference.
                lead = None;
                turn_restore_on(&mut s);
                assert_eq!(fs::read(&marker).unwrap(), enabled);
            }
        }
        settle_reload(&mut s, &done, &mut tx);
        crate::lifecycle::close_previews(&mut s);
        crate::workspace::finish(&mut s, &mut tx);
        drop((s, other, lead));

        let main = profile.open_window(Start::Ordinary);
        let args = [main.child_arg(&main.children[0])];
        let other = profile.open_window(Start::from_args(&args).unwrap());
        assert_reopened_draft(&other, "unchanged");
    }
}

#[test]
fn second_window_snapshot_and_draft_blobs_survive_stale_write_and_restore_on_restart() {
    let profile = TempProfile::new();
    let win = profile.open_window(Start::Ordinary);
    let store = block_on(TempProfile::open_store(&win));

    let project = Project {
        id: "proj-mw".into(),
        path: "/repo-mw".into(),
        temporary: false,
    };
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = project.id.clone();
    backend.session = "ses-mw".into();

    // Build initial state (rev A) with an older draft & attachment.
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    s.show_chat();
    let mut ui = crate::workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    crate::workspace::opened(&mut s, &project);
    let _ = crate::workspace::bound(&mut s, &backend);
    s.draft = TextEdit::new("stale draft v1");
    let att_v1 = sample_device_attachment("old.txt", b"old-bytes");
    assert!(s.composer.draft.attach(att_v1));
    crate::workspace::capture(&mut s);

    let snap_stale = s.workspace.as_ref().unwrap().snapshot_with_stashed(None);
    let stale_bytes = crate::workspace::encode(&snap_stale).unwrap();
    let stale_payloads = draft_payloads(&snap_stale);

    // Start the stale async save future before advancing the staged snapshot (C03 fence).
    store.stage(&stale_bytes, &[]);
    let stale_write =
        store.start_save_draft_snapshot::<crate::workspace::Snapshot>(stale_bytes, stale_payloads);

    // Now apply newer text, newer attachment, and a preference change (file_wrap = true).
    crate::workspace::toggle_file_wrap(&mut s);
    assert!(crate::workspace::file_wrap(&s));
    s.draft = TextEdit::new("fresh draft v2");
    s.composer.draft.attachments.clear();
    let att_v2 = sample_device_attachment("fresh.txt", b"fresh-bytes-v2");
    assert!(s.composer.draft.attach(att_v2.clone()));
    crate::workspace::capture(&mut s);

    let snap_fresh = s.workspace.as_ref().unwrap().snapshot_with_stashed(None);
    let fresh_bytes = crate::workspace::encode(&snap_fresh).unwrap();
    let fresh_payloads = draft_payloads(&snap_fresh);
    store.stage(&fresh_bytes, &[]);

    // Even when polled after staging v2, the stale v1 write must be fenced (returns Ok(false))
    // and must never overwrite the fresh v2 snapshot or blobs.
    let stale_published = block_on(stale_write).unwrap();
    assert!(!stale_published);
    store
        .save_draft_snapshot_exit::<crate::workspace::Snapshot>(fresh_bytes, fresh_payloads)
        .unwrap();
    drop((store, win));

    // Simulate restart: reopen the profile window, hydrate snapshot + blobs, verify draft/attachment/pref/reading.
    let restarted_win = profile.open_window(Start::Ordinary);
    let restarted_store = block_on(TempProfile::open_store(&restarted_win));
    let loaded = block_on(restarted_store.load_draft_snapshot::<crate::workspace::Snapshot>())
        .unwrap()
        .expect("restarted snapshot loaded");
    assert_eq!(loaded.file_wrap, Some(true));
    let restored_file_wrap = loaded.file_wrap.unwrap_or(false);

    let mut restored = crate::init();
    let mut restored_ui = crate::workspace::Ui::new();
    restored_ui.fixture_hydrate(loaded);
    restored_ui.fixture_ready();
    restored.shell.file_wrap = restored_file_wrap;
    restored.workspace = Some(restored_ui);
    restored.show_chat();
    let restored_text = crate::workspace::bound(&mut restored, &backend);
    restored.draft = TextEdit::new(restored_text);

    // Verify reading position restore alongside hydrated text, attachment, and preference.
    let (mut reader, _lane) = Reader::fixture_open();
    let bookmark = Bookmark::Message {
        id: "msg-04".into(),
        offset: -18.0,
    };
    reader.anchor_in_place(bookmark.clone());
    restored.messages = sample_rows("msg", 8);
    restored.reader = Some(reader);
    restored.phase = Phase::Ready;
    let mut tx = Tx::default();
    assert!(crate::chat::reader::renderer_ready(&mut restored, &mut tx));

    assert_eq!(restored.draft.text, "fresh draft v2");
    assert_eq!(restored.composer.draft.attachments, vec![att_v2]);
    assert!(crate::workspace::file_wrap(&restored));
    assert_eq!(
        restored.transcript_display.reading().bookmark(false),
        bookmark
    );
}

#[test]
fn second_window_policy_stamp_detects_same_length_clear_and_preserves_recall_quota_document() {
    let profile = TempProfile::new();
    let main_win = profile.open_window(Start::Ordinary);
    let owner_store = block_on(TempProfile::open_store(&main_win));

    // Verify C03 policy_stamp detects Clear even when windows-v1.json byte length is unchanged.
    let stamp_initial = policy_stamp(&profile.0);
    block_on(async {
        owner_store.begin_startup_mutation();
        assert!(owner_store.clear_startup_state().await.unwrap().all_ok());
    });
    let stamp_cleared = policy_stamp(&profile.0);
    assert_ne!(stamp_initial, stamp_cleared);

    // Verify C03 recall persistence document respects quota admission and preserves valid entries + model picks.
    let mut doc = prompt_history::Document::default();
    assert!(doc.prepend("first prompt".into()));
    assert!(doc.prepend("second prompt".into()));
    assert!(doc.set_agent_model("build".into(), "openai".into(), "gpt-5".into()));
    // Oversized entry must be refused without corrupting existing entries or agent model preference.
    let oversized = "x".repeat(prompt_history::MAX_WRITE_BYTES + 1);
    assert!(!doc.prepend(oversized));
    assert_eq!(doc.history(), &["second prompt", "first prompt"]);
    assert_eq!(
        doc.agent_models().get("build"),
        Some(&("openai".to_owned(), "gpt-5".to_owned()))
    );
}
