use super::*;
use MarkerKind::*;
use serde_json::json;

fn marker(message: &str, kind: MarkerKind, ordinal: u64) -> Marker {
    Marker::from(codenomad_client::timeline::Marker {
        message,
        kind,
        ordinal,
        continued: false,
        omitted_before: false,
        tool_name: (kind == Tool).then_some("read"),
    })
}

fn check(t: &Timeline, indices: &[usize]) {
    assert_eq!(t.rail_len(), indices.len());
    for (i, &source) in indices.iter().enumerate() {
        assert_eq!(t.source_index(i), source);
    }
    for source in 0..t.markers.len() {
        assert_eq!(
            t.rail_index(source),
            indices.iter().position(|&v| v == source)
        );
    }
}

#[test]
fn active_details_follow_one_message_and_collapse_on_visible_text() {
    let mut t = Timeline::default();
    t.markers = vec![
        marker("user", User, 0),
        marker("mixed", Reasoning, 0),
        marker("mixed", Assistant, 0),
        marker("mixed", Tool, 0),
        marker("mixed", Tool, 1),
        marker("tools", Tool, 0),
        marker("tools", Reasoning, 0),
        marker("reply", Assistant, 0),
        marker("compact", Compaction, 0),
    ];
    let settings = json!({"read": false, "thinking": false, "user": false, "assistant": false, "compaction": false});
    t.sync_rail(&settings);
    check(&t, &[0, 2, 7, 8]);
    t.jump.active = Some(t.markers[3].id.clone());
    assert!(t.sync_rail(&settings));
    check(&t, &[0, 1, 2, 3, 4, 7, 8]);
    assert!(t.temporary(1) && !t.temporary(2));
    t.jump.active = Some(t.markers[4].id.clone());
    assert!(!t.sync_rail(&settings));
    t.jump.active = Some(t.markers[2].id.clone());
    t.sync_rail(&settings);
    check(&t, &[0, 2, 7, 8]);
    t.jump.active = Some(t.markers[5].id.clone());
    t.sync_rail(&settings);
    check(&t, &[0, 2, 5, 6, 7, 8]);
    t.jump.active = Some(t.markers[7].id.clone());
    t.sync_rail(&settings);
    check(&t, &[0, 2, 7, 8]);
    t.sync_rail(&Value::Null);
    check(&t, &[0, 1, 2, 3, 4, 5, 6, 7, 8]);
}

#[test]
fn collapsed_groups_follow_member_tools_and_requests_remain_reachable() {
    let mut t = Timeline::default();
    t.markers = vec![
        marker("a", Tool, 0),
        marker("b", Tool, 0),
        marker("c", Tool, 0),
    ];
    t.folded_tools
        .insert(marker("a", Tool, 1).id, (t.markers[0].id.clone(), "grep"));
    t.markers[2].pending = true;
    t.sync_rail(&json!({"grep": false}));
    check(&t, &[0, 1, 2]);
    t.sync_rail(&json!({"read": false}));
    check(&t, &[0, 2]);
    let settings = json!({"grep": false, "read": false});
    t.sync_rail(&settings);
    check(&t, &[2]);
    t.markers[2].pending = false;
    t.version += 1;
    t.sync_rail(&settings);
    assert!(!t.has_rail());
}

#[test]
fn temporary_details_cannot_restore_chat_hidden_tools() {
    let mut s = crate::init();
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "showThinkingBlocks": true,
            "toolCallExpansionDefaults": {"tools": {"read": "hidden"}}
        }),
    );
    let blocks = [Reasoning, Tool, Assistant].map(|kind| codenomad_client::timeline::Marker {
        message: "mixed",
        kind,
        ordinal: 0,
        continued: false,
        omitted_before: false,
        tool_name: (kind == Tool).then_some("read"),
    });
    let (visible, _) = super::super::filters::project(&s, blocks.to_vec());
    let mut t = Timeline::default();
    t.markers = visible;
    t.jump.active = Some(t.markers[0].id.clone());
    t.sync_rail(&json!({"thinking": false, "read": true}));
    check(&t, &[0, 1]);
    assert!(t.markers.iter().all(|m| m.kind != Tool));
}
