use super::*;
use MarkerKind::*;
use serde_json::json;

fn row(id: &str, seq: u64, kind: Kind) -> Entry {
    Entry {
        id: id.into(),
        seq,
        kind,
        tools: 0,
        reasoning: 0,
        text: Some(0),
        tool_name: None,
        tool_names: None,
        layout: None,
        omitted: None,
    }
}

#[test]
fn projection_keeps_resident_order_and_never_reinstates_a_hidden_row() {
    let index = [
        row("z", 0, Kind::User),
        row("hidden", 2, Kind::System),
        row("a", 8, Kind::Assistant),
        row("middle", 14, Kind::User),
        row("b", 16, Kind::Assistant),
        row("tail", 18, Kind::Compaction),
    ];
    let message = |message, ordinal| Marker {
        message,
        kind: Assistant,
        ordinal,
        continued: false,
        omitted_before: false,
        tool_name: None,
    };
    let a = [message("a", 9), message("a", 11)];
    let b = [message("b", 7)];
    let resident = [
        Resident {
            message: "hidden",
            markers: &[],
        },
        Resident {
            message: "a",
            markers: &a,
        },
        Resident {
            message: "b",
            markers: &b,
        },
    ];
    let rail = project(&index, &resident, WindowPosition::Historical).unwrap();
    assert_eq!(
        rail.iter()
            .map(|x| (x.message, x.ordinal))
            .collect::<Vec<_>>(),
        [
            ("z", 0),
            ("a", 9),
            ("a", 11),
            ("middle", 0),
            ("b", 7),
            ("tail", 0)
        ]
    );
}

#[test]
fn audit_chat_indexed_tools_keep_the_resident_names_and_ordinals() {
    let index = [serde_json::from_value(json!({
        "id":"tools","seq":1,"type":"assistant","tools":2,"reasoning":1,
        "text":0,"toolName":"read","toolNames":["read","grep"],"layout":"XXR"
    }))
    .unwrap()];
    let read = Marker {
        message: "tools",
        kind: Tool,
        ordinal: 0,
        continued: false,
        omitted_before: false,
        tool_name: Some("read"),
    };
    let grep = Marker {
        ordinal: 1,
        tool_name: Some("grep"),
        ..read
    };
    let resident = [Resident {
        message: "tools",
        markers: &[read, grep],
    }];
    let before = project(&index, &resident, WindowPosition::Latest).unwrap();
    let after = project(&index, &[], WindowPosition::Latest).unwrap();
    assert_eq!(&after[..2], &before);
}

#[test]
fn outline_tools_consume_only_visible_names_across_the_gap() {
    let mut entry = json!({
        "id":"gap","seq":1,"type":"assistant","tools":3,"reasoning":0,
        "layout":"X-X","toolName":"read","toolNames":["read","grep"],
        "omitted":{"reasoning":0,"text":0,"continues":false}
    });
    for (names, expected) in [
        (json!(["read", "grep"]), [Some("read"), Some("grep")]),
        (json!(["", "custom.🧪"]), [None, Some("custom.🧪")]),
        (json!(["custom.🧪", ""]), [Some("custom.🧪"), None]),
    ] {
        entry["toolNames"] = names;
        let index = [serde_json::from_value(entry.clone()).unwrap()];
        let rail = project(&index, &[], WindowPosition::Latest).unwrap();
        assert_eq!(
            rail.iter()
                .map(|m| (m.ordinal, m.tool_name))
                .collect::<Vec<_>>(),
            [(0, expected[0]), (2, expected[1])]
        );
    }
}

#[test]
fn outline_tools_legacy_names_do_not_leak_into_later_markers() {
    let mut legacy = row("old", 0, Kind::Assistant);
    legacy.tools = 2;
    for layout in [None, Some("XX")] {
        legacy.layout = layout.map(str::to_owned);
        for representative in [None, Some("read"), Some(" grep ")] {
            legacy.tool_name = representative.map(str::to_owned);
            let rail = project(std::slice::from_ref(&legacy), &[], WindowPosition::Latest).unwrap();
            assert_eq!(rail[0].tool_name, representative);
            assert_eq!(rail[1].tool_name, None);
        }
    }
}

#[test]
fn omitted_runs_keep_the_native_anchor_ordinals() {
    for (skipped, ordinal, continued) in [(0, 0, true), (3, 3, false)] {
        let record = serde_json::from_value(json!({
            "id":"step","seq":33,"type":"assistant","tools":5,"reasoning":0,
            "toolName":" read ","toolNames":[" read ","grep"],"layout":"XT-TX",
            "omitted":{"text":skipped,"reasoning":0,"continues":true}
        }))
        .unwrap();
        let index = [record];
        let rail = project(&index, &[], WindowPosition::Latest).unwrap();
        assert_eq!(
            rail.iter()
                .map(|x| (x.kind, x.ordinal, x.continued, x.omitted_before))
                .collect::<Vec<_>>(),
            [
                (Tool, 0, false, false),
                (Assistant, 0, false, false),
                (Assistant, ordinal, continued, true),
                (Tool, 4, false, false)
            ]
        );
        assert_eq!(rail[0].tool_name, Some(" read "));
        assert_eq!(rail[3].tool_name, Some("grep"));
    }
}

#[test]
fn counts_only_keep_unknown_text_and_bound_the_tool_fallback() {
    let index = [Entry {
        tools: u64::MAX,
        reasoning: 15,
        text: None,
        ..row("old", 1, Kind::Assistant)
    }];
    let rail = project(&index, &[], WindowPosition::Latest).unwrap();
    assert_eq!(rail.len(), 1002);
    assert_eq!(rail[0].kind, Reasoning);
    assert_eq!(rail[1].kind, Assistant);
    assert_eq!(rail[1001].ordinal, 999);
}

#[test]
fn a_complete_latest_roll_keeps_the_old_outline_before_the_new_rows() {
    let index = [row("z2", 20, Kind::User), row("z1", 30, Kind::User)];
    let ids: Vec<_> = (0..200).rev().map(|i| format!("a{i:03}")).collect();
    let markers: Vec<_> = ids
        .iter()
        .map(|id| Marker {
            message: id,
            kind: User,
            ordinal: 0,
            continued: false,
            omitted_before: false,
            tool_name: None,
        })
        .collect();
    let resident: Vec<_> = markers
        .iter()
        .map(|marker| Resident {
            message: marker.message,
            markers: std::slice::from_ref(marker),
        })
        .collect();
    let rail = project(&index, &resident, WindowPosition::Latest).unwrap();
    assert_eq!(
        rail[..2].iter().map(|m| m.message).collect::<Vec<_>>(),
        ["z2", "z1"]
    );
    assert_eq!(rail[2..], markers);
    let error = project(&index, &resident, WindowPosition::Historical).unwrap_err();
    assert!(error.is::<UnplacedWindow>());
}

#[test]
fn shell_outline_entries_project_tool_markers_while_hidden_controls_stay_omitted() {
    let index = [
        row("u1", 1, Kind::User),
        row("sh1", 2, Kind::Shell),
        row("syn", 3, Kind::Synthetic),
        row("idl", 4, Kind::Idle),
        row("skl", 5, Kind::Skill),
        row("ag", 6, Kind::AgentSwitched),
        row("md", 7, Kind::ModelSwitched),
        row("loc", 8, Kind::LocationSwitched),
    ];
    let rail = project(&index, &[], WindowPosition::Latest).unwrap();
    assert_eq!(
        rail,
        vec![
            Marker {
                message: "u1",
                kind: User,
                ordinal: 0,
                continued: false,
                omitted_before: false,
                tool_name: None,
            },
            Marker {
                message: "sh1",
                kind: Tool,
                ordinal: 0,
                continued: false,
                omitted_before: false,
                tool_name: Some("shell"),
            },
        ]
    );
}
