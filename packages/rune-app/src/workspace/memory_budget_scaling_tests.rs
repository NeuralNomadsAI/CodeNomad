use super::cache::Cache;
use super::memory_budget::{Limits, Pool, enforce_with, measure};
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

fn build_inactive_files_git_tab(
    workspace_id: &str,
    file_preview_bytes: usize,
    git_diff_bytes: usize,
) -> (Cache, Option<crate::missions::Panel>) {
    let mut s = crate::init();
    s.phase = Phase::Ready;
    let backend = test_backend(workspace_id);
    let mut files = crate::files::Ui::new(
        backend.clone(),
        "/project".into(),
        Default::default(),
        Arc::new(|| {}),
    );
    files
        .reader
        .fixture_set_preview("/project", "big.txt", vec![b'a'; file_preview_bytes]);
    s.files = Some(files);
    crate::git::connected(&mut s, &backend);
    if let Some(git) = s.git.owner.as_mut() {
        git.fixture_load_diff(
            "diff.rs",
            "a".repeat(git_diff_bytes / 2),
            "b".repeat(git_diff_bytes / 2),
        );
    }
    (Cache::take(&mut s), None)
}

#[test]
fn desktop_limits_scale_with_physical_ram_within_bounds() {
    let gib = 1024u64 * 1024 * 1024;
    assert_eq!(Limits::for_desktop_ram(None), Limits::NATIVE);
    assert_eq!(Limits::for_desktop_ram(Some(0)), Limits::NATIVE);
    assert_eq!(
        Limits::for_desktop_ram(Some(4 * gib)).global_bytes,
        Limits::DESKTOP_MIN_GLOBAL_BYTES
    );
    let at_16 = Limits::for_desktop_ram(Some(16 * gib));
    assert_eq!(at_16.global_bytes, ((16 * gib as u128) * 4 / 100) as usize);
    assert_eq!(at_16.inactive_history_bytes, at_16.global_bytes / 4);
    assert_eq!(
        Limits::for_desktop_ram(Some(64 * gib)).global_bytes,
        Limits::DESKTOP_MAX_GLOBAL_BYTES
    );
    assert_eq!(
        Limits::for_desktop_ram(Some(128 * gib)).global_bytes,
        Limits::DESKTOP_MAX_GLOBAL_BYTES
    );
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    {
        let detected = codenomad_host_process::total_physical_memory_bytes();
        assert!(
            detected.is_some_and(|ram| ram >= 512 * 1024 * 1024),
            "host physical memory query must report positive RAM, got {detected:?}"
        );
    }
}

#[test]
fn inactive_file_and_git_caches_evict_before_warm_conversations() {
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.messages.push(message_with_size("active", 4_000));
    s.session_snapshots.fixture_save_warm(
        "ws-active",
        "ses-warm-1",
        &[message_with_size("w1", 20_000)],
    );
    s.session_snapshots.fixture_save_warm(
        "ws-active",
        "ses-warm-2",
        &[message_with_size("w2", 20_000)],
    );
    let warm_before = s.session_snapshots.retained_bytes();

    let mut ui = Ui::new();
    let (cache, missions) = build_inactive_files_git_tab("tab-files", 32_000, 32_000);
    ui.push_fixture_entry("tab-files", 1, cache, missions);
    s.workspace = Some(ui);

    let before = measure(&s);
    let files_git_before = before.get(Pool::FilesAndGit);
    assert!(files_git_before >= 64_000);

    // Set budget so shedding inactive file/git caches alone satisfies the ceiling.
    let moderate_limit = before.total().saturating_sub(files_git_before / 2);
    let after_moderate = enforce_with(
        &mut s,
        Limits {
            global_bytes: moderate_limit,
            inactive_history_bytes: usize::MAX,
            inactive_history_rows: usize::MAX,
        },
    );
    assert!(after_moderate.total() <= moderate_limit);
    assert_eq!(
        after_moderate.get(Pool::FilesAndGit),
        0,
        "inactive file and git caches must evict first"
    );
    assert_eq!(
        s.session_snapshots.retained_bytes(),
        warm_before,
        "warm conversation snapshots must stay intact while inactive file/git eviction suffices"
    );

    // Tighten budget further: now warm conversation snapshots evict down to the ceiling.
    let tight_limit = after_moderate.total().saturating_sub(warm_before / 4);
    let after_tight = enforce_with(
        &mut s,
        Limits {
            global_bytes: tight_limit,
            inactive_history_bytes: usize::MAX,
            inactive_history_rows: usize::MAX,
        },
    );
    assert!(after_tight.total() <= tight_limit);
    assert!(
        s.session_snapshots.retained_bytes() < warm_before,
        "warm conversation snapshots must evict once inactive file/git caches are gone"
    );
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn process_private_bytes() -> Option<(usize, usize)> {
    #[repr(C)]
    struct ProcessMemoryCountersEx {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
        private_usage: usize,
    }
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut std::ffi::c_void,
            counters: *mut ProcessMemoryCountersEx,
            cb: u32,
        ) -> i32;
    }
    let mut counters: ProcessMemoryCountersEx = unsafe { std::mem::zeroed() };
    counters.cb = std::mem::size_of::<ProcessMemoryCountersEx>() as u32;
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
    (ok != 0).then_some((counters.private_usage, counters.working_set_size))
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn synthetic_heavy_conversation(seed: usize) -> Vec<crate::history::Row> {
    // 48 rows: user prompts, assistant prose, reasoning blocks, and tool calls with JSON
    // inputs, metadata and outputs. Decoding bounds the large outputs.
    let mut rows = Vec::with_capacity(48);
    for turn in 0..24 {
        let user_text = format!(
            "Turn {turn} in session {seed}: inspect module layout and verify invariants. {}",
            "u".repeat(1024)
        );
        rows.push(
            crate::history::decode_message(&serde_json::json!({
                "id": format!("s{seed:02}-u{turn:02}"),
                "type": "user",
                "time": { "created": 1_700_000_000_000u64 + (turn as u64) * 2000 },
                "text": user_text
            }))
            .unwrap()
            .into(),
        );
        rows.push(
            crate::history::decode_message(&serde_json::json!({
                "id": format!("s{seed:02}-a{turn:02}"),
                "type": "assistant",
                "agent": "build",
                "model": { "providerID": "fixture", "id": "fixture" },
                "time": {
                    "created": 1_700_000_001_000u64 + (turn as u64) * 2000,
                    "completed": 1_700_000_001_500u64 + (turn as u64) * 2000
                },
                "content": [
                    {
                        "type": "reasoning",
                        "text": format!("reasoning-{seed}-{turn}: {}", "r".repeat(16 * 1024))
                    },
                    {
                        "type": "tool",
                        "id": format!("call-{seed}-{turn}"),
                        "name": "read",
                        "state": {
                            "status": "completed",
                            "input": {
                                "filePath": format!("src/mod_{seed}/file_{turn}.rs"),
                                "offset": 1,
                                "limit": 500
                            },
                            "output": format!("output-{seed}-{turn}:\n{}", "o".repeat(96 * 1024)),
                            "metadata": {
                                "preview": format!("preview-{seed}-{turn}: {}", "m".repeat(32 * 1024)),
                                "truncated": false
                            }
                        }
                    },
                    {
                        "type": "text",
                        "text": format!("Summary for session {seed} turn {turn}: {}", "t".repeat(4 * 1024))
                    }
                ]
            }))
            .unwrap()
            .into(),
        );
    }
    rows
}

/// Compares the size estimate with process memory, so it has to run alone.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[test]
#[ignore = "memory measurement: run alone, see scripts/rune/QUALIFICATION.md"]
fn fifty_heavy_synthetic_conversations_fit_and_release_memory_on_eviction_and_close() {
    let mut s = crate::init();
    // The production budgets of this host.
    let ram = codenomad_host_process::total_physical_memory_bytes();
    let max_warm = crate::chat::session_cache::warm_bytes_for_desktop_ram(ram);
    #[cfg(windows)]
    let global_limit = Limits::for_desktop_ram(ram).global_bytes;
    *s.session_snapshots = crate::chat::session_cache::Cache::with_limits(None, max_warm);

    #[cfg(windows)]
    let mem_before = process_private_bytes();

    // Populate 50 heavy synthetic conversations (~1.4 MiB retained each).
    // Split across two workspaces so we verify both pressure eviction and project close.
    for idx in 0..50 {
        let rows = synthetic_heavy_conversation(idx);
        let ws = if idx < 30 { "ws-heavy-a" } else { "ws-heavy-b" };
        s.session_snapshots
            .fixture_save_warm(ws, &format!("ses-heavy-{idx:02}"), &rows);
    }

    let estimated_50 = s.session_snapshots.retained_bytes();
    let count_50 = s.session_snapshots.entry_count();

    #[cfg(windows)]
    let mem_after_50 = process_private_bytes();

    if max_warm >= 200 * 1024 * 1024 {
        assert_eq!(
            count_50, 50,
            "all 50 heavy conversations must fit when desktop warm budget ({max_warm}) >= 200 MiB"
        );
    }
    assert!(
        estimated_50 <= max_warm,
        "retained bytes ({estimated_50}) must stay within warm budget ({max_warm})"
    );

    // Halve the budget: the oldest warm snapshots must evict down to it.
    let target_limit = estimated_50 / 2;
    let after_evict = enforce_with(
        &mut s,
        Limits {
            global_bytes: target_limit,
            inactive_history_bytes: usize::MAX,
            inactive_history_rows: usize::MAX,
        },
    );
    let estimated_after_evict = s.session_snapshots.retained_bytes();
    assert!(
        after_evict.total() <= target_limit,
        "the halved budget must evict warm snapshots ({} <= {target_limit})",
        after_evict.total()
    );
    assert!(estimated_after_evict < estimated_50);

    #[cfg(windows)]
    let mem_after_evict = process_private_bytes();

    // Close both projects: all remaining snapshots and heap memory must be released.
    s.session_snapshots.remove_workspace("ws-heavy-a");
    s.session_snapshots.remove_workspace("ws-heavy-b");
    assert_eq!(s.session_snapshots.retained_bytes(), 0);
    assert_eq!(s.session_snapshots.entry_count(), 0);

    #[cfg(windows)]
    {
        let mem_after_close = process_private_bytes();
        if let (Some((priv0, ws0)), Some((priv1, ws1)), Some((priv2, _)), Some((priv3, ws3))) =
            (mem_before, mem_after_50, mem_after_evict, mem_after_close)
        {
            let delta_50 = priv1.saturating_sub(priv0);
            let ratio = if estimated_50 > 0 {
                delta_50 as f64 / estimated_50 as f64
            } else {
                0.0
            };
            eprintln!(
                "[warm-memory-measure] max_warm={:.1} MiB global_limit={:.1} MiB count={count_50} \
                 estimated_50={:.1} MiB private_delta_50={:.1} MiB (ratio={ratio:.2}x) \
                 ws_delta_50={:.1} MiB | after_half_evict: est={:.1} MiB priv_delta={:.1} MiB \
                 | after_close: est=0 MiB priv_delta={:.1} MiB ws_delta={:.1} MiB",
                max_warm as f64 / (1024.0 * 1024.0),
                global_limit as f64 / (1024.0 * 1024.0),
                estimated_50 as f64 / (1024.0 * 1024.0),
                delta_50 as f64 / (1024.0 * 1024.0),
                ws1.saturating_sub(ws0) as f64 / (1024.0 * 1024.0),
                estimated_after_evict as f64 / (1024.0 * 1024.0),
                priv2.saturating_sub(priv0) as f64 / (1024.0 * 1024.0),
                priv3.saturating_sub(priv0) as f64 / (1024.0 * 1024.0),
                ws3.saturating_sub(ws0) as f64 / (1024.0 * 1024.0),
            );
            // Real OS private bytes must drop meaningfully once all 50 conversations are closed.
            assert!(
                priv3 < priv1.saturating_sub(estimated_50 / 2),
                "closing projects must release real OS private memory (peak={priv1}, after_close={priv3}, est={estimated_50})"
            );
        }
    }
}
