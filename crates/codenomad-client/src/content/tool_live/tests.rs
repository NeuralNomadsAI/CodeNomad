use super::super::Part;
use super::apply::apply;
use super::execute::{execute_calls, execute_files};
use super::{Fit, LIVE_BYTES, apply_at};
use serde_json::json;
use std::sync::Arc;

#[test]
fn large_execute_progress_keeps_statuses_and_pages_recover_missing_calls() {
    let row = |metadata| {
        crate::history::decode_message(&json!({
            "id":"row","type":"assistant","content":[
                {"type":"tool","id":"call","name":"execute","state":{"status":"running","input":{},"metadata":metadata}}
            ]
        })).unwrap()
    };
    let mut live = row(json!({}));
    let calls: Vec<_> = (0..4)
        .map(|index| {
            json!({
                "tool":"write","status":if index == 3 {"running"} else {"completed"},
                "input":{"filePath":format!("{index}.txt"),"content":"x".repeat(70 * 1024)}
            })
        })
        .collect();
    let Fit::Applied(tool) = apply(
        &mut live,
        "session.tool.progress",
        &json!({"id":"call","metadata":{"toolCalls":calls}}),
    ) else {
        panic!("large progress snapshot was lost")
    };
    assert_eq!(execute_calls(&tool.metadata).len(), 4);
    assert_eq!(tool.metadata["toolCalls"][3]["status"], "running");
    assert!(
        execute_calls(&tool.metadata)
            .iter()
            .all(|call| call["tool"] == "write")
    );
    assert!(
        execute_calls(&tool.metadata)
            .iter()
            .any(|call| call.get("input").is_none())
    );
    assert!(
        execute_calls(&tool.metadata)
            .iter()
            .any(|call| call.get("input").is_some())
    );
    assert!(tool.bytes + tool.output_bytes <= LIVE_BYTES);

    // Mixed sizes: only oversized inputs are dropped, keeping smaller call titles intact.
    let mut mixed = row(json!({}));
    let Fit::Applied(trimmed) = apply(
        &mut mixed,
        "session.tool.progress",
        &json!({"id":"call","metadata":{"toolCalls":[
            {"tool":"read","status":"completed","input":{"filePath":"small.rs"}},
            {"tool":"write","status":"running","input":{"filePath":"big.txt","content":"x".repeat(LIVE_BYTES)}}
        ]}}),
    ) else {
        panic!("mixed progress snapshot was lost")
    };
    assert_eq!(
        trimmed.metadata["toolCalls"][0]["input"]["filePath"],
        "small.rs"
    );
    assert!(trimmed.metadata["toolCalls"][1].get("input").is_none());
    assert!(trimmed.bytes + trimmed.output_bytes <= LIVE_BYTES);

    let mut behind = [Arc::new(row(
        json!({"title":"HTTP title","toolCalls":calls[..1]}),
    ))];
    crate::content::merge_page(&[Arc::new(live.clone())], &mut behind).unwrap();
    let Part::Tool(restored) = &behind[0].parts[0] else {
        panic!("tool part")
    };
    assert_eq!(execute_calls(&restored.metadata).len(), 4);
    assert_eq!(restored.metadata["title"], "HTTP title");
    assert_eq!(
        restored.metadata["toolCalls"][0]["input"]["content"]
            .as_str()
            .unwrap()
            .len(),
        70 * 1024
    );

    let older = row(json!({"toolCalls":calls[..1]}));
    let mut ahead = [Arc::new(row(json!({"toolCalls":calls})))];
    crate::content::merge_page(&[Arc::new(older)], &mut ahead).unwrap();
    let Part::Tool(restored) = &ahead[0].parts[0] else {
        panic!("tool part")
    };
    assert_eq!(execute_calls(&restored.metadata).len(), 4);
}

#[test]
fn input_appends_but_progress_replaces() {
    let mut row = crate::history::decode_message(&json!({"id":"row","type":"assistant"})).unwrap();
    let events = [
        ("input.started", json!({"id":"call","name":"bash"})),
        ("input.delta", json!({"id":"call","delta":"{\"command\":"})),
        ("input.delta", json!({"id":"call","delta":"\"sample\"}"})),
    ];
    for (kind, data) in events {
        assert!(matches!(
            apply(&mut row, &format!("session.tool.{kind}"), &data),
            Fit::Applied(_)
        ));
    }
    let Part::Tool(tool) = &row.parts[0] else {
        panic!("tool part")
    };
    assert_eq!(tool.input, "{\"command\":\"sample\"}");
    for (kind, data) in [
        ("called", json!({"id":"call","input":{"command":"sample"}})),
        (
            "progress",
            json!({"id":"call","metadata":{"output":"first","title":"old"}}),
        ),
        (
            "progress",
            json!({"id":"call","metadata":{"output":"second"}}),
        ),
    ] {
        assert!(matches!(
            apply(&mut row, &format!("session.tool.{kind}"), &data),
            Fit::Applied(_)
        ));
    }
    let Part::Tool(tool) = &row.parts[0] else {
        panic!("tool part")
    };
    assert_eq!(tool.metadata, json!({"output":"second"}));
    assert!(matches!(
        apply(
            &mut row,
            "session.tool.input.delta",
            &json!({"id":"call","delta":"stale"})
        ),
        Fit::Drop
    ));
    assert!(matches!(
        apply(
            &mut row,
            "session.tool.progress",
            &json!({"id":"missing","metadata":{}})
        ),
        Fit::Repair
    ));
}

#[test]
fn running_http_page_without_timestamp_preserves_live_start() {
    let mut live = crate::history::decode_message(&json!({"id":"row","type":"assistant"})).unwrap();
    assert!(matches!(
        apply_at(
            &mut live,
            "session.tool.input.started",
            &json!({"id":"call","name":"bash"}),
            Some(1_000)
        ),
        Fit::Applied(_)
    ));
    assert!(matches!(
        apply_at(
            &mut live,
            "session.tool.called",
            &json!({"id":"call","input":{"command":"sleep 5"}}),
            Some(2_000)
        ),
        Fit::Applied(_)
    ));
    let mut fetched = [Arc::new(
        crate::history::decode_message(&json!({
            "id":"row","type":"assistant","content":[
                {"type":"tool","id":"call","name":"bash","state":{"status":"running","input":{"command":"sleep 5"}}}
            ]
        }))
        .unwrap(),
    )];
    crate::content::merge_page(&[Arc::new(live)], &mut fetched).unwrap();
    let Part::Tool(tool) = &fetched[0].parts[0] else {
        panic!("tool part")
    };
    assert_eq!(tool.started, Some(2_000));
}

#[test]
fn tool_success_and_failed_settle_immediately_with_end_timestamp() {
    let mut live = crate::history::decode_message(&json!({"id":"row","type":"assistant"})).unwrap();
    assert!(matches!(
        apply_at(
            &mut live,
            "session.tool.input.started",
            &json!({"id":"a","name":"bash"}),
            Some(1_000)
        ),
        Fit::Applied(_)
    ));
    assert!(matches!(
        apply_at(
            &mut live,
            "session.tool.called",
            &json!({"id":"a","input":{"command":"echo hi"}}),
            Some(2_000)
        ),
        Fit::Applied(_)
    ));
    assert!(matches!(
        apply_at(
            &mut live,
            "session.tool.progress",
            &json!({"id":"a","metadata":{"output":"hi"}}),
            Some(2_500)
        ),
        Fit::Applied(_)
    ));
    let Fit::Settled(done) = apply_at(
        &mut live,
        "session.tool.success",
        &json!({"id":"a","content":[
            {"type":"text","text":"hi"},
            {"type":"file","name":"report.pdf","mime":"application/pdf","uri":"file:///report.pdf"},
            {"type":"file","name":"ready.png","mime":"image/png","uri":"https://example.test/ready.png"},
            {"type":"file","name":"absent.png","mime":"image/png","uri":"file:///absent.png"}
        ]}),
        Some(5_000),
    ) else {
        panic!("expected Settled")
    };
    assert_eq!(done.status, "completed");
    assert_eq!(done.started, Some(2_000));
    assert_eq!(done.ended, Some(5_000));
    assert_eq!(done.output, "hi");
    assert_eq!(done.metadata["output"], "hi");
    assert_eq!(done.pictures.len(), 3);
    assert!(!done.pictures[0].is_image());
    assert!(matches!(
        done.pictures[1].source,
        super::super::PictureSource::Http(_)
    ));

    // A stale running HTTP page must not revert a settled SSE tool or restart its timer.
    let mut stale = [Arc::new(
        crate::history::decode_message(&json!({
            "id":"row","type":"assistant","content":[
                {"type":"tool","id":"a","name":"bash","time":{"ran":2000},"state":{"status":"running","input":{"command":"echo hi"}}}
            ]
        }))
        .unwrap(),
    )];
    crate::content::merge_page(&[Arc::new(live.clone())], &mut stale).unwrap();
    let Part::Tool(merged) = &stale[0].parts[0] else {
        panic!("tool part")
    };
    assert_eq!(merged.status, "completed");
    assert_eq!(merged.ended, Some(5_000));
    assert_eq!(merged.output, "hi");

    assert!(matches!(
        apply_at(
            &mut live,
            "session.tool.input.started",
            &json!({"id":"b","name":"bash"}),
            Some(6_000)
        ),
        Fit::Applied(_)
    ));
    assert!(matches!(
        apply_at(
            &mut live,
            "session.tool.called",
            &json!({"id":"b","input":{"command":"false"}}),
            Some(6_500)
        ),
        Fit::Applied(_)
    ));
    let Fit::Applied(failed) = apply_at(
        &mut live,
        "session.tool.failed",
        &json!({"id":"b","error":{"message":"exit 1"}}),
        Some(8_000),
    ) else {
        panic!("expected Applied for complete inline failed tool")
    };
    assert_eq!(failed.status, "error");
    assert_eq!(failed.error, "exit 1");
    assert_eq!(failed.ended, Some(8_000));

    // Even if `called` was missed and live stayed `streaming`, a running HTTP page inherits `ended`.
    assert!(matches!(
        apply_at(
            &mut live,
            "session.tool.input.started",
            &json!({"id":"c","name":"bash"}),
            Some(9_000)
        ),
        Fit::Applied(_)
    ));
    assert!(matches!(
        apply_at(
            &mut live,
            "session.tool.success",
            &json!({"id":"c"}),
            Some(11_000)
        ),
        Fit::Settled(_)
    ));
    let mut running_c = [Arc::new(
        crate::history::decode_message(&json!({
            "id":"row","type":"assistant","content":[
                {"type":"tool","id":"c","name":"bash","time":{"ran":9500},"state":{"status":"running","input":{"command":"true"}}}
            ]
        }))
        .unwrap(),
    )];
    crate::content::merge_page(&[Arc::new(live)], &mut running_c).unwrap();
    let merged_c = running_c[0]
        .parts
        .iter()
        .find_map(|part| match part {
            Part::Tool(tool) if tool.id == "c" => Some(tool),
            _ => None,
        })
        .expect("merged tool c");
    assert_eq!(merged_c.ended, Some(11_000));

    // A terminal SSE event still settles a running tool on a completed assistant row.
    let mut done_row = crate::history::decode_message(&json!({
        "id":"done","type":"assistant","time":{"completed":12_000},"content":[
            {"type":"tool","id":"late","name":"bash","time":{"ran":10_000},"state":{"status":"running","input":{"command":"sleep 1"}}}
        ]
    }))
    .unwrap();
    let Fit::Settled(late) = apply_at(
        &mut done_row,
        "session.tool.success",
        &json!({"id":"late"}),
        Some(13_000),
    ) else {
        panic!("expected Settled on completed row")
    };
    assert_eq!(late.ended, Some(13_000));

    // Late called, progress or duplicate terminal events after settlement are dropped.
    assert!(matches!(
        apply_at(
            &mut done_row,
            "session.tool.progress",
            &json!({"id":"late","metadata":{"output":"overwrite"}}),
            Some(14_000)
        ),
        Fit::Drop
    ));
    assert!(matches!(
        apply_at(
            &mut done_row,
            "session.tool.failed",
            &json!({"id":"late"}),
            Some(15_000)
        ),
        Fit::Drop
    ));
    // Completed HTTP page that still reports the tool running preserves SSE ended.
    let mut stale_done = [Arc::new(
        crate::history::decode_message(&json!({
            "id":"done","type":"assistant","time":{"completed":12_000},"content":[
                {"type":"tool","id":"late","name":"bash","time":{"ran":10_000},"state":{"status":"running","input":{"command":"sleep 1"}}}
            ]
        }))
        .unwrap(),
    )];
    crate::content::merge_page(&[Arc::new(done_row)], &mut stale_done).unwrap();
    let Part::Tool(merged_late) = &stale_done[0].parts[0] else {
        panic!("tool part")
    };
    assert_eq!(merged_late.ended, Some(13_000));

    // Oversized non-object execute metadata returns Repair without panicking, and equal-length
    // execute toolCalls preserve HTTP inputs while adopting settled SSE statuses.
    let mut exec_row =
        crate::history::decode_message(&json!({"id":"ex","type":"assistant"})).unwrap();
    assert!(matches!(
        apply_at(
            &mut exec_row,
            "session.tool.input.started",
            &json!({"id":"e1","name":"execute"}),
            Some(1_000)
        ),
        Fit::Applied(_)
    ));
    assert!(matches!(
        apply_at(
            &mut exec_row,
            "session.tool.called",
            &json!({"id":"e1","input":{"code":"1"}}),
            Some(1_500)
        ),
        Fit::Applied(_)
    ));
    assert!(matches!(
        apply_at(
            &mut exec_row,
            "session.tool.progress",
            &json!({"id":"e1","metadata":"x".repeat(LIVE_BYTES + 32)}),
            Some(1_600)
        ),
        Fit::Repair
    ));
    assert!(matches!(
        apply_at(
            &mut exec_row,
            "session.tool.progress",
            &json!({"id":"e1","metadata":{"toolCalls":[{"tool":"read","status":"completed"}]}}),
            Some(1_700)
        ),
        Fit::Applied(_)
    ));
    let mut exec_http = [Arc::new(
        crate::history::decode_message(&json!({
            "id":"ex","type":"assistant","content":[
                {"type":"tool","id":"e1","name":"execute","state":{"status":"running",
                 "metadata":{"toolCalls":[{"tool":"read","status":"running","input":{"filePath":"a.rs"}}]}}}
            ]
        }))
        .unwrap(),
    )];
    crate::content::merge_page(&[Arc::new(exec_row)], &mut exec_http).unwrap();
    let Part::Tool(merged_exec) = &exec_http[0].parts[0] else {
        panic!("tool part")
    };
    assert_eq!(merged_exec.metadata["toolCalls"][0]["status"], "completed");
    assert_eq!(
        merged_exec.metadata["toolCalls"][0]["input"]["filePath"],
        "a.rs"
    );
}

#[test]
fn durable_tool_checkpoint_events_are_dropped_without_triggering_repair() {
    let mut row = crate::history::decode_message(&json!({"id":"m1","type":"assistant"})).unwrap();
    assert!(matches!(
        apply_at(
            &mut row,
            "session.tool.input.started",
            &json!({"id":"t1","name":"execute"}),
            Some(1_000)
        ),
        Fit::Applied(_)
    ));
    assert!(matches!(
        apply_at(
            &mut row,
            "session.tool.called",
            &json!({"id":"t1","input":{"code":"1"}}),
            Some(1_100)
        ),
        Fit::Applied(_)
    ));
    assert!(matches!(
        apply_at(
            &mut row,
            "session.tool.durable",
            &json!({"id":"t1","data":{"checkpoint":1}}),
            Some(1_200)
        ),
        Fit::Drop
    ));
}

#[test]
fn merge_page_preserves_fetched_tool_ordinal_when_live_sse_replaces_active_tool() {
    let mut live =
        crate::history::decode_message(&json!({"id":"step","type":"assistant"})).unwrap();
    assert!(matches!(
        apply_at(
            &mut live,
            "session.tool.input.started",
            &json!({"id":"pending","name":"read"}),
            Some(1_000)
        ),
        Fit::Applied(_)
    ));
    assert!(matches!(
        apply_at(
            &mut live,
            "session.tool.called",
            &json!({"id":"pending","input":{"filePath":"a.rs"}}),
            Some(1_500)
        ),
        Fit::Applied(_)
    ));
    // Simulate windowFilteredV1 returning an active tool with native toolOrdinal: 2
    // while live SSE state is newer (running vs streaming, or newer progress) with tool_ordinal: None.
    let mut fetched = [Arc::new(
        crate::history::decode_message(&json!({
            "id":"step","type":"assistant","time":{"completed":2_000},"content":[
                {"type":"tool","id":"pending","name":"read","partIndex":3,"toolOrdinal":2,
                 "state":{"status":"streaming","input":{}}}
            ]
        }))
        .unwrap(),
    )];
    crate::content::merge_page(&[Arc::new(live)], &mut fetched).unwrap();
    let Part::Tool(merged) = &fetched[0].parts[0] else {
        panic!("tool part")
    };
    assert_eq!(merged.status, "running");
    assert_eq!(merged.part_index, Some(3));
    assert_eq!(merged.tool_ordinal, Some(2));
}

#[test]
fn execute_live_files_survive_stale_reconcile_and_trim_when_oversized() {
    let row = |metadata| {
        crate::history::decode_message(&json!({
            "id":"row","type":"assistant","content":[
                {"type":"tool","id":"call","name":"execute","state":{"status":"running","input":{"code":"run()"},"metadata":metadata}}
            ]
        }))
        .unwrap()
    };
    let patch_a1 = "@@ -1 +1 @@\n-old\n+v1\n";
    let patch_a2 = "@@ -1 +1,2 @@\n-old\n+v2\n+more\n";
    let patch_b = "@@ -0,0 +1 @@\n+new\n";

    let mut live = row(json!({}));
    let Fit::Applied(_) = apply(
        &mut live,
        "session.tool.progress",
        &json!({
            "id":"call",
            "metadata":{
                "toolCalls":[
                    {"tool":"edit","status":"completed"},
                    {"tool":"write","status":"running"}
                ],
                "files":[
                    {"file":"src/a.rs","status":"modified","additions":2,"deletions":1,"patch":patch_a2},
                    {"file":"src/b.rs","status":"added","additions":1,"deletions":0,"patch":patch_b}
                ]
            }
        }),
    ) else {
        panic!("expected live execute files progress to apply")
    };

    // Stale HTTP page without `files` preserves live `files` and `toolCalls`.
    let mut stale_no_files = [Arc::new(row(json!({
        "title":"HTTP title",
        "toolCalls":[{"tool":"edit","status":"running","input":{"filePath":"src/a.rs"}}]
    })))];
    crate::content::merge_page(&[Arc::new(live.clone())], &mut stale_no_files).unwrap();
    let Part::Tool(restored) = &stale_no_files[0].parts[0] else {
        panic!("tool part")
    };
    assert_eq!(restored.metadata["title"], "HTTP title");
    assert_eq!(execute_calls(&restored.metadata).len(), 2);
    assert_eq!(execute_files(&restored.metadata).len(), 2);
    assert_eq!(restored.metadata["files"][0]["patch"], patch_a2);
    assert_eq!(restored.metadata["files"][1]["file"], "src/b.rs");

    // Equal file count keeps newer live `files` when live `toolCalls` are ahead.
    let mut live_single = row(json!({}));
    let Fit::Applied(_) = apply(
        &mut live_single,
        "session.tool.progress",
        &json!({
            "id":"call",
            "metadata":{
                "toolCalls":[{"tool":"edit","status":"completed"}],
                "files":[{"file":"src/a.rs","status":"modified","additions":2,"deletions":1,"patch":patch_a2}]
            }
        }),
    ) else {
        panic!("expected single file progress to apply")
    };
    let mut stale_same_len = [Arc::new(row(json!({
        "toolCalls":[{"tool":"edit","status":"running"}],
        "files":[{"file":"src/a.rs","status":"modified","additions":1,"deletions":1,"patch":patch_a1}]
    })))];
    crate::content::merge_page(&[Arc::new(live_single)], &mut stale_same_len).unwrap();
    let Part::Tool(updated) = &stale_same_len[0].parts[0] else {
        panic!("tool part")
    };
    assert_eq!(updated.metadata["files"][0]["patch"], patch_a2);

    // Newer HTTP snapshot with more calls/files is not overwritten by older live state.
    let older_live = row(json!({
        "toolCalls":[{"tool":"edit","status":"completed"}],
        "files":[{"file":"src/a.rs","status":"modified","patch":patch_a1}]
    }));
    let mut ahead_http = [Arc::new(row(json!({
        "toolCalls":[
            {"tool":"edit","status":"completed"},
            {"tool":"write","status":"completed"}
        ],
        "files":[
            {"file":"src/a.rs","status":"modified","patch":patch_a2},
            {"file":"src/b.rs","status":"added","patch":patch_b}
        ]
    })))];
    crate::content::merge_page(&[Arc::new(older_live)], &mut ahead_http).unwrap();
    let Part::Tool(kept) = &ahead_http[0].parts[0] else {
        panic!("tool part")
    };
    assert_eq!(execute_files(&kept.metadata).len(), 2);
    assert_eq!(kept.metadata["files"][0]["patch"], patch_a2);

    // Files-only live progress merges into HTTP metadata without inventing empty `toolCalls`.
    let mut files_only_live = row(json!({}));
    let Fit::Applied(_) = apply(
        &mut files_only_live,
        "session.tool.progress",
        &json!({
            "id":"call",
            "metadata":{
                "files":[{"file":"src/a.rs","status":"modified","patch":patch_a1}]
            }
        }),
    ) else {
        panic!("expected files-only progress")
    };
    let mut http_title_only = [Arc::new(row(json!({"title":"Running"})))];
    crate::content::merge_page(&[Arc::new(files_only_live)], &mut http_title_only).unwrap();
    let Part::Tool(merged_files_only) = &http_title_only[0].parts[0] else {
        panic!("tool part")
    };
    assert_eq!(merged_files_only.metadata["title"], "Running");
    assert!(merged_files_only.metadata.get("toolCalls").is_none());
    assert_eq!(execute_files(&merged_files_only.metadata).len(), 1);

    // Oversized progress trims `toolCalls[*].input` before touching `files[*].patch`.
    let mut trim_inputs_first = row(json!({}));
    let Fit::Applied(kept_patches) = apply(
        &mut trim_inputs_first,
        "session.tool.progress",
        &json!({
            "id":"call",
            "metadata":{
                "toolCalls":[
                    {"tool":"write","status":"completed","input":{"content":"x".repeat(LIVE_BYTES)}}
                ],
                "files":[
                    {"file":"src/a.rs","status":"modified","additions":1,"deletions":1,"patch":patch_a1}
                ]
            }
        }),
    ) else {
        panic!("expected input-trimmed progress to apply")
    };
    assert!(kept_patches.metadata["toolCalls"][0].get("input").is_none());
    assert_eq!(kept_patches.metadata["files"][0]["patch"], patch_a1);
    assert!(kept_patches.bytes + kept_patches.output_bytes <= LIVE_BYTES);

    // When `files[*].patch` itself exceeds LIVE_BYTES, only the oversized patch is dropped,
    // keeping smaller patches + file stats, and HTTP merge recovers the dropped patch.
    let huge_patch = format!("@@ -1 +1 @@\n-old\n+{}\n", "z".repeat(LIVE_BYTES));
    let mut trim_huge_patch = row(json!({}));
    let Fit::Applied(trimmed_files) = apply(
        &mut trim_huge_patch,
        "session.tool.progress",
        &json!({
            "id":"call",
            "metadata":{
                "toolCalls":[
                    {"tool":"edit","status":"completed"},
                    {"tool":"write","status":"completed"}
                ],
                "files":[
                    {"file":"src/huge.rs","status":"modified","additions":1,"deletions":1,"patch":huge_patch},
                    {"file":"src/small.rs","status":"added","additions":1,"deletions":0,"patch":patch_b}
                ]
            }
        }),
    ) else {
        panic!("expected patch-trimmed progress to apply")
    };
    assert!(trimmed_files.metadata["files"][0].get("patch").is_none());
    assert_eq!(trimmed_files.metadata["files"][0]["additions"], 1);
    assert_eq!(trimmed_files.metadata["files"][0]["deletions"], 1);
    assert_eq!(trimmed_files.metadata["files"][1]["patch"], patch_b);
    assert!(trimmed_files.bytes + trimmed_files.output_bytes <= LIVE_BYTES);

    let mut http_with_huge = [Arc::new(row(json!({
        "toolCalls":[{"tool":"edit","status":"completed"}],
        "files":[{"file":"src/huge.rs","status":"modified","additions":1,"deletions":1,"patch":huge_patch}]
    })))];
    crate::content::merge_page(&[Arc::new(trim_huge_patch)], &mut http_with_huge).unwrap();
    let Part::Tool(recovered) = &http_with_huge[0].parts[0] else {
        panic!("tool part")
    };
    assert_eq!(execute_files(&recovered.metadata).len(), 2);
    assert_eq!(recovered.metadata["files"][0]["patch"], huge_patch);
    assert_eq!(recovered.metadata["files"][1]["patch"], patch_b);
}

#[test]
fn execute_files_shrinking_respects_which_side_is_ahead_on_tool_calls() {
    let row = |metadata| {
        crate::history::decode_message(&json!({
            "id":"row","type":"assistant","content":[
                {"type":"tool","id":"call","name":"execute","state":{"status":"running","input":{"code":"run()"},"metadata":metadata}}
            ]
        }))
        .unwrap()
    };
    let patch_v1 = "@@ -1 +1 @@\n-old\n+v1\n";
    let patch_v2 = "@@ -1 +1,2 @@\n-old\n+v2\n+more\n";
    let tmp_patch = "@@ -0,0 +1 @@\n+tmp\n";

    // (a) Stale SSE (`bash` still running, 2 files) vs newer HTTP (`bash` completed, shrunk to 1 file or 0 files) -> keeps HTTP files.
    let stale_sse = row(json!({
        "toolCalls":[{"tool":"bash","status":"running"}],
        "files":[
            {"file":"src/a.rs","status":"modified","additions":1,"deletions":1,"patch":patch_v1},
            {"file":"tmp.txt","status":"added","additions":1,"deletions":0,"patch":tmp_patch}
        ]
    }));
    let mut newer_http_shrunk = [Arc::new(row(json!({
        "toolCalls":[{"tool":"bash","status":"completed"}],
        "files":[
            {"file":"src/a.rs","status":"modified","additions":2,"deletions":1,"patch":patch_v2}
        ]
    })))];
    crate::content::merge_page(&[Arc::new(stale_sse.clone())], &mut newer_http_shrunk).unwrap();
    let Part::Tool(merged) = &newer_http_shrunk[0].parts[0] else {
        panic!("tool part")
    };
    assert_eq!(merged.metadata["toolCalls"][0]["status"], "completed");
    assert_eq!(execute_files(&merged.metadata).len(), 1);
    assert_eq!(merged.metadata["files"][0]["patch"], patch_v2);

    let mut newer_http_empty = [Arc::new(row(json!({
        "toolCalls":[{"tool":"bash","status":"completed"}],
        "files":[]
    })))];
    crate::content::merge_page(&[Arc::new(stale_sse)], &mut newer_http_empty).unwrap();
    let Part::Tool(merged_empty) = &newer_http_empty[0].parts[0] else {
        panic!("tool part")
    };
    assert_eq!(execute_files(&merged_empty.metadata).len(), 0);

    // (b) Newer SSE (`bash` completed, shrunk to 1 file or 0 files) vs stale HTTP (`bash` running, 2 files) -> keeps SSE files.
    let newer_sse_shrunk = row(json!({
        "toolCalls":[{"tool":"bash","status":"completed"}],
        "files":[
            {"file":"src/a.rs","status":"modified","additions":2,"deletions":1,"patch":patch_v2}
        ]
    }));
    let mut stale_http = [Arc::new(row(json!({
        "toolCalls":[{"tool":"bash","status":"running"}],
        "files":[
            {"file":"src/a.rs","status":"modified","additions":1,"deletions":1,"patch":patch_v1},
            {"file":"tmp.txt","status":"added","additions":1,"deletions":0,"patch":tmp_patch}
        ]
    })))];
    crate::content::merge_page(&[Arc::new(newer_sse_shrunk)], &mut stale_http).unwrap();
    let Part::Tool(merged_sse) = &stale_http[0].parts[0] else {
        panic!("tool part")
    };
    assert_eq!(merged_sse.metadata["toolCalls"][0]["status"], "completed");
    assert_eq!(execute_files(&merged_sse.metadata).len(), 1);
    assert_eq!(merged_sse.metadata["files"][0]["patch"], patch_v2);

    let newer_sse_empty = row(json!({
        "toolCalls":[{"tool":"bash","status":"completed"}],
        "files":[]
    }));
    let mut stale_http_for_empty = [Arc::new(row(json!({
        "toolCalls":[{"tool":"bash","status":"running"}],
        "files":[
            {"file":"src/a.rs","status":"modified","additions":1,"deletions":1,"patch":patch_v1},
            {"file":"tmp.txt","status":"added","additions":1,"deletions":0,"patch":tmp_patch}
        ]
    })))];
    crate::content::merge_page(&[Arc::new(newer_sse_empty)], &mut stale_http_for_empty).unwrap();
    let Part::Tool(merged_sse_empty) = &stale_http_for_empty[0].parts[0] else {
        panic!("tool part")
    };
    assert_eq!(execute_files(&merged_sse_empty.metadata).len(), 0);
    assert_eq!(merged_sse_empty.metadata["files"], json!([]));

    // A trimmed newer v2 entry with changed stats must not inherit an older v1 HTTP patch.
    let trimmed_v2_sse = row(json!({
        "toolCalls":[{"tool":"bash","status":"completed"}],
        "files":[
            {"file":"src/a.rs","status":"modified","additions":5,"deletions":2}
        ]
    }));
    let mut stale_http_v1 = [Arc::new(row(json!({
        "toolCalls":[{"tool":"bash","status":"running"}],
        "files":[
            {"file":"src/a.rs","status":"modified","additions":1,"deletions":1,"patch":patch_v1}
        ]
    })))];
    crate::content::merge_page(&[Arc::new(trimmed_v2_sse)], &mut stale_http_v1).unwrap();
    let Part::Tool(no_stale_patch) = &stale_http_v1[0].parts[0] else {
        panic!("tool part")
    };
    assert_eq!(no_stale_patch.metadata["files"][0]["additions"], 5);
    assert!(no_stale_patch.metadata["files"][0].get("patch").is_none());
}
