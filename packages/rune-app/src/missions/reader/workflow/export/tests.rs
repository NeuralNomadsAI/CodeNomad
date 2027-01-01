use super::*;
use rune_theme_codenomad::missions::{
    CHECK_CIRCLE, CIRCLE_SLASH, StatusTone, WORKFLOW,
    workflow::{WORKFLOW_METRICS, WorkflowEdge, WorkflowEdgeTone, WorkflowLoopRow},
};

fn rich_scene() -> WorkflowScene {
    WorkflowScene {
        nodes: vec![
            WorkflowNode {
                id: "root".into(),
                position: [0.0, 0.0],
                size: [WORKFLOW_METRICS.root_width, WORKFLOW_METRICS.root_height],
                parent: None,
                title: "Ship \"v2\" <alpha> & beta\nline2".into(),
                help: None,
                kind: WorkflowNodeKind::Root {
                    status_label: "Running".into(),
                    status_tone: StatusTone::Running,
                    playbook_label: Some("Delivery".into()),
                    revision_label: Some("rev 4".into()),
                },
            },
            WorkflowNode {
                id: "step:a".into(),
                position: [0.0, 0.0],
                size: [WORKFLOW_METRICS.task_width, WORKFLOW_METRICS.task_height],
                parent: None,
                title: "Audit & verify C:\\".into(),
                help: None,
                kind: WorkflowNodeKind::Task {
                    glyph: &CHECK_CIRCLE,
                    status_label: "Done".into(),
                    status_tone: StatusTone::Completed,
                    verdict_label: Some("Pass".into()),
                    verdict_tone: Some(StatusTone::Completed),
                    role_model: "specialist".into(),
                    retired: false,
                    changed_badge: None,
                },
            },
            WorkflowNode {
                id: "loop:review".into(),
                position: [0.0, 0.0],
                size: [WORKFLOW_METRICS.loop_width, 120.0],
                parent: None,
                title: "Review".into(),
                help: None,
                kind: WorkflowNodeKind::CollapsedLoop {
                    subtitle: "10 rounds".into(),
                    status_tone: StatusTone::Running,
                    rows: (1..=10)
                        .map(|i| WorkflowLoopRow {
                            step_id: format!("step:r{i}"),
                            round_label: format!("#{i}"),
                            title: format!("Pass {i}"),
                            glyph: &CHECK_CIRCLE,
                            status_label: "Done".into(),
                            status_tone: StatusTone::Completed,
                            verdict_label: (i == 1).then(|| "Pass".into()),
                            verdict_tone: (i == 1).then_some(StatusTone::Completed),
                            retired: false,
                            selected: false,
                        })
                        .collect(),
                },
            },
            WorkflowNode {
                id: "sub:card".into(),
                position: [0.0, 0.0],
                size: [
                    WORKFLOW_METRICS.sub_mission_width,
                    WORKFLOW_METRICS.sub_mission_height,
                ],
                parent: None,
                title: "Collapsed sub".into(),
                help: None,
                kind: WorkflowNodeKind::SubMissionCard {
                    glyph: &WORKFLOW,
                    status_label: "Idle".into(),
                    status_tone: StatusTone::Idle,
                    summary: "3 tasks".into(),
                    expand_label: "Expand".into(),
                    open_label: "Open".into(),
                },
            },
            WorkflowNode {
                id: "sub:empty".into(),
                position: [0.0, 0.0],
                size: WORKFLOW_METRICS.group_min_size,
                parent: None,
                title: "Empty group".into(),
                help: None,
                kind: WorkflowNodeKind::SubMissionGroup {
                    glyph: &WORKFLOW,
                    status_label: "Loading".into(),
                    status_tone: StatusTone::Idle,
                    collapse_label: "Collapse".into(),
                    open_label: "Open".into(),
                },
            },
            WorkflowNode {
                id: "sub:full".into(),
                position: [0.0, 0.0],
                size: WORKFLOW_METRICS.group_min_size,
                parent: None,
                title: "Expanded sub".into(),
                help: None,
                kind: WorkflowNodeKind::SubMissionGroup {
                    glyph: &WORKFLOW,
                    status_label: "Running".into(),
                    status_tone: StatusTone::Running,
                    collapse_label: "Collapse".into(),
                    open_label: "Open".into(),
                },
            },
            WorkflowNode {
                id: "sub:full:step:child".into(),
                position: [0.0, 0.0],
                size: [WORKFLOW_METRICS.task_width, WORKFLOW_METRICS.task_height],
                parent: Some("sub:full".into()),
                title: "Child task".into(),
                help: None,
                kind: WorkflowNodeKind::Task {
                    glyph: &CIRCLE_SLASH,
                    status_label: "Retired".into(),
                    status_tone: StatusTone::Idle,
                    verdict_label: None,
                    verdict_tone: None,
                    role_model: "specialist".into(),
                    retired: true,
                    changed_badge: None,
                },
            },
        ],
        edges: vec![
            WorkflowEdge {
                id: "e1".into(),
                from: "root".into(),
                to: "step:a".into(),
                label: None,
                tone: WorkflowEdgeTone::Default,
                dashed: false,
            },
            WorkflowEdge {
                id: "e2".into(),
                from: "step:a".into(),
                to: "loop:review".into(),
                label: Some("next <1>".into()),
                tone: WorkflowEdgeTone::Active,
                dashed: true,
            },
            WorkflowEdge {
                id: "e3".into(),
                from: "loop:review".into(),
                to: "sub:full:step:child".into(),
                label: None,
                tone: WorkflowEdgeTone::Muted,
                dashed: false,
            },
            WorkflowEdge {
                id: "e-dangling".into(),
                from: "root".into(),
                to: "missing".into(),
                label: None,
                tone: WorkflowEdgeTone::Default,
                dashed: false,
            },
        ],
    }
}

#[test]
fn scene_to_mermaid_covers_all_node_kinds_escapes_labels_and_renders_svg() {
    let mmd = scene_to_mermaid(&rich_scene());
    assert!(mmd.starts_with("flowchart TD\n"));
    assert!(mmd.contains("Ship &quot;v2&quot; &lt;alpha&gt; &amp; beta line2"));
    assert!(mmd.contains("n0([\""));
    assert!(mmd.contains("n1[\"Audit &amp; verify C:\\\\<br/>Done · Pass<br/>specialist\"]"));
    assert!(mmd.contains("#1 Pass 1 (Done / Pass)"));
    assert!(mmd.contains("+2"));
    assert!(mmd.contains("n3[[\"Collapsed sub<br/>Idle · 3 tasks\"]]"));
    assert!(mmd.contains("n4[[\"Empty group<br/>Loading\"]]"));
    assert!(!mmd.contains("subgraph n4"));
    assert!(mmd.contains("subgraph n5[\"Expanded sub<br/>Running\"]"));
    assert!(mmd.contains("n1 -.->|\"next &lt;1&gt;\"| n2"));
    assert!(!mmd.contains("missing"));

    let svg = mermaid_svg(&mmd).expect("exported Mermaid should render as standalone SVG");
    assert!(svg.contains("<svg") && svg.contains("</svg>"));
}

#[test]
fn oversized_scene_still_exports_mermaid_text_while_svg_reports_too_large() {
    let mut nodes = vec![WorkflowNode {
        id: "root".into(),
        position: [0.0, 0.0],
        size: [WORKFLOW_METRICS.root_width, WORKFLOW_METRICS.root_height],
        parent: None,
        title: "Root".into(),
        help: None,
        kind: WorkflowNodeKind::Root {
            status_label: "Idle".into(),
            status_tone: StatusTone::Idle,
            playbook_label: None,
            revision_label: None,
        },
    }];
    let mut edges = Vec::new();
    for i in 0..501 {
        nodes.push(WorkflowNode {
            id: format!("t{i}"),
            position: [0.0, 0.0],
            size: [WORKFLOW_METRICS.task_width, WORKFLOW_METRICS.task_height],
            parent: None,
            title: format!("T{i}"),
            help: None,
            kind: WorkflowNodeKind::Task {
                glyph: &CHECK_CIRCLE,
                status_label: "Done".into(),
                status_tone: StatusTone::Completed,
                verdict_label: None,
                verdict_tone: None,
                role_model: String::new(),
                retired: false,
                changed_badge: None,
            },
        });
        edges.push(WorkflowEdge {
            id: format!("e{i}"),
            from: "root".into(),
            to: format!("t{i}"),
            label: None,
            tone: WorkflowEdgeTone::Default,
            dashed: false,
        });
    }
    let mmd = scene_to_mermaid(&WorkflowScene { nodes, edges });
    assert!(mmd.contains("n0 --> n501"));
    assert_eq!(mermaid_svg(&mmd), Err(MermaidSvgError::TooLarge));
}

#[test]
fn export_filename_sanitizes_paths_and_falls_back_cleanly() {
    assert_eq!(
        export_filename("Fix ../auth/bug", "msn_123"),
        "fix-auth-bug-workflow.svg"
    );
    assert_eq!(export_filename("日本語", "msn_123"), "msn-123-workflow.svg");
    assert_eq!(export_filename("!!!", "///"), "mission-workflow.svg");
}
