use super::{
    Project, inventory, projects::project, session_create::session, sessions::sort_root_sessions,
};
use serde_json::{Value, json};

#[test]
fn catalogue_admits_windows_and_posix_locations_without_client_os_assumptions() {
    for path in [r"D:\Project", r"\\Server\Share\Project", "/Project"] {
        let project = project(&json!({"id":"workspace", "location":{"directory":path}})).unwrap();
        assert!(
            session(
                &json!({"id":"session", "location":{"directory":path}}),
                &project
            )
            .is_ok()
        );
    }
    let project = Project {
        id: "workspace".into(),
        path: r"D:\Project".into(),
        temporary: false,
    };
    assert!(
        session(
            &json!({"id":"session", "location":{"directory":"d:/PROJECT/"}}),
            &project
        )
        .is_ok()
    );
}

#[test]
fn foreign_locations_and_native_workspace_scopes_are_rejected() {
    let project = Project {
        id: "workspace".into(),
        path: "/Project".into(),
        temporary: false,
    };
    for path in [
        "/project",
        "/Project/nested",
        "/other",
        r"C:\Project",
        "relative",
    ] {
        assert!(
            session(
                &json!({"id":"session", "location":{"directory":path}}),
                &project
            )
            .is_err()
        );
    }
    for workspace in [json!("foreign"), Value::Null] {
        let location = json!({"directory":"/Project", "workspaceID":workspace});
        assert!(session(&json!({"id":"session", "location":location}), &project).is_err());
        assert!(super::projects::project(&json!({"id":"workspace", "location":location})).is_err());
    }
    assert!(
        super::projects::project(&json!({"id":"workspace", "location":{"directory":"relative"}}))
            .is_err()
    );
}

#[test]
fn project_decodes_temporary_flag_with_false_default() {
    let temp = project(&json!({
        "id": "ws-temp",
        "location": {"directory": "/tmp/ws"},
        "temporary": true
    }))
    .unwrap();
    assert!(temp.temporary);
    let normal = project(&json!({
        "id": "ws-normal",
        "location": {"directory": "/tmp/ws"}
    }))
    .unwrap();
    assert!(!normal.temporary);
    let malformed = project(&json!({
        "id": "ws-bad",
        "location": {"directory": "/tmp/ws"},
        "temporary": "yes"
    }))
    .unwrap();
    assert!(!malformed.temporary);
}

#[test]
fn inventory_decode_extracts_latest_session_activity_timestamp() {
    let page = inventory::decode_page(&json!({
        "data": [
            {
                "id": "ses_long",
                "title": "Long synthetic history",
                "location": {"directory": "/tmp/ws"},
                "time": {"created": 1, "busy": 0, "idle": 1}
            },
            {
                "id": "ses_short",
                "title": "Short conversation",
                "location": {"directory": "/tmp/ws"},
                "time": {"created": 1, "busy": 0, "idle": 1}
            },
            {
                "id": "ses_recent",
                "title": "Recent activity",
                "location": {"directory": "/tmp/ws"},
                "time": {"created": 1, "updated": 500}
            }
        ],
        "cursor": {}
    }))
    .unwrap();
    let mut rows: Vec<_> = page
        .members
        .into_iter()
        .map(|m| (m.updated, m.session))
        .collect();
    sort_root_sessions(&mut rows);
    let ordered: Vec<_> = rows.into_iter().map(|(ts, s)| (ts, s.id)).collect();
    assert_eq!(
        ordered,
        vec![
            (500, "ses_recent".into()),
            (1, "ses_short".into()),
            (1, "ses_long".into()),
        ]
    );
}
