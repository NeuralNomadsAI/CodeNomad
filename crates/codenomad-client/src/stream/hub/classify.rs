//! Frame routing and classification for the shared SSE hub.

pub(in crate::stream) struct InstanceEventRoute<'a> {
    pub(in crate::stream) workspace: Option<std::borrow::Cow<'a, str>>,
    pub(in crate::stream) native_kind: Option<std::borrow::Cow<'a, str>>,
    pub(in crate::stream) session: Option<std::borrow::Cow<'a, str>>,
    pub(super) is_streaming_delta: bool,
    pub(super) is_tool_delta: bool,
}

#[derive(serde::Deserialize)]
struct NativeEventData<'a> {
    #[serde(default, borrow, rename = "sessionID")]
    session_id: Option<std::borrow::Cow<'a, str>>,
}

#[derive(serde::Deserialize)]
struct NativeEventType<'a> {
    #[serde(default, borrow, rename = "type")]
    kind: Option<std::borrow::Cow<'a, str>>,
    #[serde(default, borrow)]
    data: Option<NativeEventData<'a>>,
}

#[derive(serde::Deserialize)]
struct InstanceEventHeader<'a> {
    #[serde(default, borrow, rename = "type")]
    kind: Option<std::borrow::Cow<'a, str>>,
    #[serde(default, borrow, rename = "instanceId")]
    workspace: Option<std::borrow::Cow<'a, str>>,
    #[serde(default, borrow)]
    event: Option<NativeEventType<'a>>,
}

pub(super) fn route_instance_event<'a>(
    kind: &str,
    data: &'a str,
) -> Option<InstanceEventRoute<'a>> {
    if !(kind.is_empty() || kind == "message") || data.is_empty() {
        return None;
    }
    if !data.contains("\"instance.event\"") && !data.contains("\\u") {
        return None;
    }
    let header = serde_json::from_str::<InstanceEventHeader<'a>>(data.trim()).ok()?;
    if header.kind.as_deref() != Some("instance.event") {
        return None;
    }
    let (native_kind, session) = match header.event {
        Some(event) => (event.kind, event.data.and_then(|data| data.session_id)),
        None => (None, None),
    };
    let is_tool_delta = matches!(
        native_kind.as_deref(),
        Some(
            "session.tool.input.started"
                | "session.tool.input.delta"
                | "session.tool.input.ended"
                | "session.tool.progress"
        )
    );
    let is_streaming_delta = is_tool_delta
        || matches!(
            native_kind.as_deref(),
            Some(
                "session.text.delta"
                    | "session.text.started"
                    | "session.text.ended"
                    | "session.reasoning.delta"
                    | "session.reasoning.started"
                    | "session.reasoning.ended"
            )
        );
    Some(InstanceEventRoute {
        workspace: header.workspace,
        native_kind,
        session,
        is_streaming_delta,
        is_tool_delta,
    })
}

pub(super) enum FrameClass {
    None,
    ReplayStatus {
        id: String,
        connected: bool,
    },
    ReplayStopped {
        id: String,
        error: bool,
    },
    WorkspaceStopped(String),
    WorkspaceLocationChanged(String),
    SessionMoved {
        workspace: String,
        session: String,
        destination: Option<String>,
        foreign_workspace: bool,
    },
    SessionDeleted {
        workspace: String,
        session: String,
    },
    HistoryChanged {
        workspace: String,
        session: String,
    },
}

pub(super) fn classify_frame_routed(
    kind: &str,
    data: &str,
    route: Option<&InstanceEventRoute<'_>>,
) -> FrameClass {
    let Some(route) = route else {
        return classify_frame(kind, data);
    };
    let Some(native) = route.native_kind.as_deref() else {
        return FrameClass::None;
    };
    if native == "session.moved" {
        return classify_frame(kind, data);
    }
    let Some(workspace) = route
        .workspace
        .as_deref()
        .filter(|id| crate::history::valid_id(id))
    else {
        return FrameClass::None;
    };
    if native == "worktree.updated" {
        return FrameClass::WorkspaceLocationChanged(workspace.to_owned());
    }
    if native == "session.deleted" {
        return match route
            .session
            .as_deref()
            .filter(|id| crate::history::valid_id(id))
        {
            Some(session) => FrameClass::SessionDeleted {
                workspace: workspace.to_owned(),
                session: session.to_owned(),
            },
            None => FrameClass::None,
        };
    }
    if super::super::sessions::is_history_mutation(native) {
        return match route
            .session
            .as_deref()
            .filter(|id| crate::history::valid_id(id))
        {
            Some(session) => FrameClass::HistoryChanged {
                workspace: workspace.to_owned(),
                session: session.to_owned(),
            },
            None => FrameClass::None,
        };
    }
    FrameClass::None
}

pub(super) fn classify_frame(kind: &str, data: &str) -> FrameClass {
    if !(kind.is_empty() || kind == "message") {
        return FrameClass::None;
    }
    if !data.contains("\"instance.eventStatus\"")
        && !data.contains("\"workspace.stopped\"")
        && !data.contains("\"workspace.worktreesChanged\"")
        && !data.contains("\"worktree.updated\"")
        && !data.contains("\"session.moved\"")
        && !data.contains("\"session.deleted\"")
        && !data.contains("\"session.revert.")
        && !data.contains("\"session.compaction.")
        && !data.contains("\"session.inbox.")
        && !data.contains("\"rpc.codenomad.session-pruning.pruned\"")
        && !data.contains("\\u")
    {
        return FrameClass::None;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(data.trim()) else {
        return FrameClass::None;
    };
    if value["type"] == "instance.eventStatus"
        && let Some(id) = value["instanceId"].as_str()
        && crate::history::valid_id(id)
    {
        if value["status"] == "disconnected"
            && matches!(
                value["reason"].as_str(),
                Some("workspace stopped" | "workspace error")
            )
        {
            return FrameClass::ReplayStopped {
                id: id.to_owned(),
                error: value["reason"] == "workspace error",
            };
        }
        return FrameClass::ReplayStatus {
            id: id.to_owned(),
            connected: value["status"] == "connected",
        };
    }
    if value["type"] == "workspace.stopped"
        && let Some(id) = value["workspaceId"].as_str()
        && crate::history::valid_id(id)
    {
        return FrameClass::WorkspaceStopped(id.to_owned());
    }
    if value["type"] == "workspace.worktreesChanged"
        && let Some(id) = value["workspaceId"].as_str()
        && crate::history::valid_id(id)
    {
        return FrameClass::WorkspaceLocationChanged(id.to_owned());
    }
    if value["type"] == "instance.event"
        && value["event"]["type"] == "worktree.updated"
        && let Some(id) = value["instanceId"].as_str()
        && crate::history::valid_id(id)
    {
        return FrameClass::WorkspaceLocationChanged(id.to_owned());
    }
    if value["type"] == "instance.event"
        && let Some(workspace) = value["instanceId"].as_str()
        && crate::history::valid_id(workspace)
    {
        if value["event"]["type"] == "session.moved" {
            let session = value["event"]["data"]["sessionID"]
                .as_str()
                .or_else(|| value["event"]["data"]["id"].as_str())
                .filter(|value| crate::history::valid_id(value))
                .unwrap_or("");
            let dest = &value["event"]["data"]["location"];
            let foreign_workspace = dest.get("workspaceID").is_some();
            let destination = (!foreign_workspace)
                .then(|| dest["directory"].as_str().map(str::to_owned))
                .flatten();
            return FrameClass::SessionMoved {
                workspace: workspace.to_owned(),
                session: session.to_owned(),
                destination,
                foreign_workspace,
            };
        }
        if value["event"]["type"] == "session.deleted"
            && let Some(session) = value["event"]["data"]["sessionID"].as_str()
            && crate::history::valid_id(session)
        {
            return FrameClass::SessionDeleted {
                workspace: workspace.to_owned(),
                session: session.to_owned(),
            };
        }
        if value["event"]["type"]
            .as_str()
            .is_some_and(super::super::sessions::is_history_mutation)
            && let Some(session) = value["event"]["data"]["sessionID"].as_str()
            && crate::history::valid_id(session)
        {
            return FrameClass::HistoryChanged {
                workspace: workspace.into(),
                session: session.into(),
            };
        }
    }
    FrameClass::None
}
