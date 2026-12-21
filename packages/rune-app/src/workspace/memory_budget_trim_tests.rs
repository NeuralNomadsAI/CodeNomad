use super::cache::Cache;
use super::memory_budget::{trim_on_memory_warning, trim_on_rest};
use super::state::Ui;
use crate::{Message, Phase};
use codenomad_client::backend::Backend;
use std::sync::Arc;

fn test_backend(workspace: &str) -> Backend {
    let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
    backend.workspace = workspace.into();
    backend.session = "ses-1".into();
    backend
}

fn message_with_size(id: &str, bytes: usize) -> crate::history::Row {
    Message {
        usage: None,
        id: id.into(),
        body: "x".repeat(bytes),
        role: "assistant".into(),
        parts: vec![],
        completed: true,
    }
    .into()
}

fn build_inactive_tab(
    workspace_id: &str,
    composer_draft: &str,
) -> (Cache, Option<crate::missions::Panel>) {
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.draft = rune::edit::TextEdit::new(composer_draft);
    s.messages.push(message_with_size(workspace_id, 10_000));
    let backend = test_backend(workspace_id);
    let mut files = crate::files::Ui::new(
        backend.clone(),
        "/project".into(),
        Default::default(),
        Arc::new(|| {}),
    );
    files
        .reader
        .fixture_set_preview("/project", "big.txt", vec![b'a'; 4_000]);
    s.files = Some(files);
    crate::git::connected(&mut s, &backend);
    if let Some(git) = s.git.owner.as_mut() {
        git.fixture_load_diff("diff.rs", "a".repeat(2_000), "b".repeat(2_000));
    }
    let mut panel = crate::missions::Panel::new(
        backend,
        Some(workspace_id.into()),
        Default::default(),
        Arc::new(|| {}),
    );
    panel.fixture_cache_body(workspace_id, "m".repeat(4_000));
    (Cache::take(&mut s), Some(panel))
}

#[test]
fn trim_on_rest_and_memory_warning_evict_expected_tiers_while_protecting_drafts() {
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.draft = rune::edit::TextEdit::new("active unsaved draft");
    s.messages.push(message_with_size("active", 8_000));
    s.transcript_display.timeline.fixture_set_excerpt_scope(
        10,
        Some(("active-hit:Assistant:0:false".into(), "active-hit".into())),
    );
    s.rail_excerpts
        .fixture_remember(10, "active-hit".into(), "a".repeat(512), 1.0);
    s.rail_excerpts
        .fixture_remember(99, "inactive-hit".into(), "z".repeat(4_096), 1.0);
    s.session_snapshots.fixture_save_warm(
        "ws-a",
        "ses-warm",
        &[message_with_size("warm-1", 12_000)],
    );

    let mut ui = Ui::new();
    let (cache, missions) = build_inactive_tab("tab-idle", "inactive unsaved draft");
    ui.push_fixture_entry("tab-idle", 1, cache, missions);
    s.workspace = Some(ui);

    // Rest trim sheds inactive hover excerpts without disturbing warm snapshots or inactive tabs.
    let warm_before = s.session_snapshots.retained_bytes();
    assert!(warm_before >= 12_000);
    trim_on_rest(&mut s);
    assert!(
        s.rail_excerpts.retained_bytes() < 2_000,
        "rest trim must evict inactive rail excerpt scopes"
    );
    assert!(
        s.rail_excerpts.retained_bytes() >= 512,
        "rest trim must preserve active rail excerpt scope"
    );
    assert_eq!(
        s.session_snapshots.retained_bytes(),
        warm_before,
        "rest trim must keep warm session snapshots intact"
    );

    // OS memory warning drops all unprotected reloadable caches while preserving active content
    // and every unsaved draft.
    trim_on_memory_warning(&mut s);
    assert_eq!(s.messages.len(), 1);
    assert_eq!(s.draft.text, "active unsaved draft");
    assert!(
        s.session_snapshots.retained_bytes() < warm_before,
        "memory warning must evict unprotected warm session snapshots"
    );
    let ui = s.workspace.as_mut().unwrap();
    let evicted_cache = ui.take_entry_cache(1).unwrap();
    assert_eq!(
        evicted_cache.history_weight().0,
        0,
        "memory warning must evict inactive unprotected tab history"
    );
    assert_eq!(
        evicted_cache.files_and_git_bytes(&mut Default::default()),
        0,
        "memory warning must evict inactive tab files and git caches"
    );
    assert_eq!(
        ui.entry_missions_ref(1).unwrap().retained_bytes(),
        0,
        "memory warning must evict inactive tab mission body cache"
    );
    let mut restored = crate::init();
    evicted_cache.apply(&mut restored);
    assert_eq!(
        restored.draft.text, "inactive unsaved draft",
        "memory warning must preserve inactive tab unsaved drafts"
    );
}
