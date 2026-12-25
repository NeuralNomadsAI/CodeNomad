use super::*;

#[test]
fn ba87_rapid_everything_then_custom_preserves_active_hidden_thinking() {
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let mut prefs = Preferences::default();
    prefs.backend = Some(backend.clone());
    prefs.fixture();
    prefs.fixture_transcript(serde_json::json!({
        "showThinkingBlocks": false,
        "thinkingBlocksExpansion": "expanded",
        "toolCallExpansionDefaults": {
            "preset": "custom",
            "thinking": "expanded",
            "tools": { "bash": "expanded", "read": "collapsed" }
        },
        "transcriptCustomPreset": {
            "showThinkingBlocks": true,
            "thinkingBlocksExpansion": "expanded",
            "toolCallExpansionDefaults": {
                "preset": "custom",
                "thinking": "expanded",
                "tools": { "bash": "expanded", "read": "collapsed" }
            }
        }
    }));
    let rev_before = prefs.revision;
    // Rapidly clicking Everything then Custom coalesces Everything out of the unsent queue:
    // the active custom profile stays unchanged (Thinking remains Hidden, not stale Expanded).
    prefs.set_transcript(None, "everything");
    prefs.set_transcript(None, "custom");
    assert!(
        prefs.revision > rev_before,
        "BA87 test must actually stage transcript batches into the pending queue"
    );
    assert_eq!(
        prefs.transcript_mode(super::super::super::TranscriptRow::Thinking, true),
        "hidden",
        "BA87: rapid Everything -> Custom must keep active custom Thinking hidden instead of reading stale transcriptCustomPreset"
    );

    // Conversely, when a row edit restores a named preset ("everything"), a subsequent queued
    // "custom" click restores the saved transcriptCustomPreset snapshot (matching patch_for).
    let mut prefs2 = Preferences::default();
    prefs2.backend = Some(backend.clone());
    prefs2.fixture();
    prefs2.fixture_transcript(serde_json::json!({
        "showThinkingBlocks": true,
        "thinkingBlocksExpansion": "expanded",
        "toolCallExpansionDefaults": {
            "preset": "everything",
            "thinking": "expanded",
            "tools": {
                "bash": "expanded",
                "read": "expanded",
                "edit": "expanded",
                "write": "expanded",
                "glob": "expanded",
                "grep": "expanded",
                "webfetch": "expanded",
                "task": "expanded",
                "question": "expanded",
                "todowrite": "expanded",
                "other": "expanded"
            }
        },
        "toolOutputExpansion": "expanded",
        "diagnosticsExpansion": "collapsed",
        "systemMessagesVisibility": "expanded",
        "toolGroupVisibility": "expanded",
        "toolInputsVisibility": "expanded",
        "showUsageMetrics": true,
        "usageMetricsExpansion": "expanded",
        "transcriptCustomPreset": {
            "showThinkingBlocks": false,
            "thinkingBlocksExpansion": "collapsed",
            "toolCallExpansionDefaults": {
                "preset": "custom",
                "thinking": "collapsed",
                "tools": { "bash": "collapsed", "read": "collapsed" }
            }
        }
    }));
    let rev2_before = prefs2.revision;
    prefs2.set_transcript(
        Some(super::super::super::TranscriptRow::Diagnostics),
        "expanded",
    );
    prefs2.set_transcript(None, "custom");
    assert!(
        prefs2.revision > rev2_before,
        "BA87 test must stage row edit and custom preset into the pending queue"
    );
    assert_eq!(
        prefs2.transcript_mode(super::super::super::TranscriptRow::Thinking, true),
        "hidden",
        "BA87: restoring Everything via row edit then selecting Custom must preview saved transcriptCustomPreset"
    );

    // Grouped row edits staged onto a named preset ("balanced") without an explicit `tools` table
    // must materialize unedited tool defaults locally instead of falling back to `expanded`.
    let mut prefs3 = Preferences::default();
    prefs3.backend = Some(backend);
    prefs3.fixture();
    prefs3.fixture_transcript(serde_json::json!({
        "showThinkingBlocks": false,
        "toolCallExpansionDefaults": {
            "preset": "balanced"
        },
        "toolOutputExpansion": "expanded"
    }));
    let rev3_before = prefs3.revision;
    prefs3.set_transcript(
        Some(super::super::super::TranscriptRow::Thinking),
        "expanded",
    );
    prefs3.set_transcript(
        Some(super::super::super::TranscriptRow::Tool("bash")),
        "collapsed",
    );
    assert!(
        prefs3.revision > rev3_before,
        "BA87 test must stage grouped row edits into the pending queue"
    );
    assert_eq!(
        prefs3.transcript_mode(super::super::super::TranscriptRow::Thinking, true),
        "expanded"
    );
    assert_eq!(
        prefs3.transcript_mode(super::super::super::TranscriptRow::Tool("bash"), true),
        "collapsed"
    );
    assert_eq!(
        prefs3.transcript_mode(super::super::super::TranscriptRow::Tool("read"), true),
        "collapsed",
        "BA87: grouped row edits from balanced without explicit tools must preserve implicit read=collapsed default"
    );
}
