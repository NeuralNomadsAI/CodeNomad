use super::*;

mod draft_priority_and_caps;
mod round_trip_and_validation;
mod save_and_byte_budget;
mod utf16_budget;

fn workspace() -> Workspace {
    Workspace {
        backend_id: None,
        server_id: None,
        folder: "/".into(),
        project_name: None,
        temporary: false,
        occurrence: 0,
        workspace_id: None,
        active_session_id: None,
        drafts: BTreeMap::new(),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    }
}

fn snapshot(workspace: Workspace) -> Snapshot {
    Snapshot {
        revision: 7,
        saved_at: 1234,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(workspace)],
        active: Some(0),
    }
}

fn value(snapshot: &Snapshot) -> Value {
    serde_json::from_slice(&encode(snapshot).unwrap()).unwrap()
}

fn from_value(value: &Value) -> Result<Snapshot, Error> {
    decode(&serde_json::to_vec(value).unwrap())
}
