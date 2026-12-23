//! What any conversation can do with the Missions of its project: the user asks an agent for a Mission, or to change
//! one. The operations are those of the application.
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use codenomad_missions::tools;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{Record, observe, rpc};
use crate::{App, Error, missions::v3_rpc, opencode_wire::Endpoint, worktrees::ownership};

const TIMEOUT: Duration = Duration::from_secs(10);

/// The next request can come from a conversation at work. The event does not say where it is.
pub(crate) fn seen(app: &App, kind: &str, event: &Value) {
    if app.missions.get().is_some()
        && matches!(kind, "session.created" | "session.execution.started")
        && let Some(session) = event["data"]["sessionID"].as_str()
    {
        app.mission_callers.lock().unwrap().insert(session.to_owned());
    }
}

/// Where conversations of the open projects are.
pub(super) async fn places(
    app: &App,
    endpoint: &Endpoint,
    stop: &CancellationToken,
    known: &mut HashMap<String, Uuid>,
) -> HashSet<String> {
    let windows: HashMap<Uuid, Option<String>> = {
        let inner = app.inner.lock().unwrap();
        let place = |window: &crate::Workspace| window.location["directory"].as_str().map(str::to_owned);
        inner.workspaces.iter().map(|window| (window.id, place(window))).collect()
    };
    for (place, window) in std::mem::take(known) {
        if windows.contains_key(&window) && tokio::fs::try_exists(&place).await.unwrap_or(false) {
            known.insert(place, window);
        }
    }
    let callers = std::mem::take(&mut *app.mission_callers.lock().unwrap());
    for session in callers {
        let place = match observe::directory(app, endpoint, stop, &session).await {
            Ok(place) => place,
            Err(observe::Unread::Failed(_)) => {
                app.mission_callers.lock().unwrap().insert(session);
                continue;
            }
            Err(_) => continue,
        };
        if !known.contains_key(&place)
            && let Some((window, _)) = ownership::resolve_session_ownership(app, &place).await
        {
            known.insert(place, window.id);
        }
    }
    known.keys().cloned().chain(windows.into_values().flatten()).collect()
}

/// None when `tool` is one of the coordinator's.
pub(super) async fn call(
    app: &App,
    record: &Record,
    session: &str,
    tool: &str,
    input: &Value,
) -> Option<Result<Value, String>> {
    let method = match (tool, input["mission"].is_string()) {
        ("control", _) if input["action"] == "delete" => "delete",
        ("list", false) => "inventory",
        ("list", true) => "document",
        ("create", _) => "create",
        ("update", _) => "update",
        ("control", _) => "control",
        _ => return None,
    };
    let answer = manage(app, record, session, method, input).await;
    Some(answer.map_err(|(_, body)| body["error"].as_str().unwrap_or("The Mission request failed").to_owned()))
}

async fn manage(app: &App, record: &Record, session: &str, method: &str, input: &Value) -> Result<Value, Error> {
    let refuse = |why: &str| crate::error(axum::http::StatusCode::CONFLICT, why);
    let endpoint = app.native.endpoint().ok_or_else(|| refuse("OpenCode is not available"))?;
    let caller = crate::opencode::session_record_with_timeout_at(app, &endpoint, session, TIMEOUT).await?;
    let directory = caller["location"]["directory"].as_str().unwrap_or_default();
    let (window, owned) = ownership::resolve_session_ownership(app, directory)
        .await
        .ok_or_else(|| refuse("The project of this conversation is not open in CodeNomad"))?;
    let reads = matches!(method, "inventory" | "document");
    let _slot = v3_rpc::acquire_slot(if reads { &app.mission_read_slot } else { &app.mission_control_slot }).await?;
    let mut opened = v3_rpc::open_workspace(app, &window.id.to_string()).await?;
    // A new Mission starts where it was asked for.
    opened.dir = owned.directory;
    let mut asker = vec![session.to_owned()];
    let mut above = caller["parentID"].as_str().map(str::to_owned);
    while let Some(parent) = above.filter(|parent| !reads && !asker.contains(parent)) {
        above = match crate::opencode::session_record_with_timeout_at(app, &endpoint, &parent, TIMEOUT).await {
            Ok(record) => record["parentID"].as_str().map(str::to_owned),
            // OpenCode keeps the subagents of a deleted conversation.
            Err((axum::http::StatusCode::NOT_FOUND, _)) => None,
            Err(failed) => return Err(failed),
        };
        asker.push(parent);
    }
    let input = translate(input, session).map_err(|why| crate::error(axum::http::StatusCode::BAD_REQUEST, &why))?;
    // The application can leave it out; an agent often works from what it read long ago.
    if method == "update" && !input["expectedRevision"].is_i64() {
        return Err(crate::error(axum::http::StatusCode::BAD_REQUEST, "revision is the one you read in the Mission"));
    }
    let mut answer = rpc::call(app, record, &opened, &asker, method, input).await?;
    Ok(match method {
        "document" => answer["mission"].take(),
        "delete" => json!({ "deleted": answer["affectedIDs"] }),
        "inventory" => {
            let rows = answer["missions"].as_array().into_iter().flatten();
            json!({ "total": answer["total"], "missions": rows.map(summary).collect::<Vec<_>>() })
        }
        "control" => summary(&answer["mission"]),
        _ => summary(&answer),
    })
}

/// The words of the tools, in those of the application.
fn translate(input: &Value, session: &str) -> Result<Value, String> {
    let mut fields = Map::new();
    for (name, value) in input.as_object().into_iter().flatten() {
        let name = match name.as_str() {
            "mission" => "missionID",
            "parent" => "parentID",
            "playbook" => "template",
            "calendar" => "schedules",
            "calendar_enabled" => "scheduleEnabled",
            "revision" => "expectedRevision",
            "conversations" => "deleteManagedSessions",
            "here" => {
                if value == true {
                    fields.insert("sessionID".into(), json!(session));
                }
                continue;
            }
            "action" | "graceful" | "title" | "objective" | "notes" | "profiles" | "start" | "offset" => name,
            _ => return Err(format!("Unknown field {name}")),
        };
        if value.is_null() {
            continue;
        }
        // An empty parent leaves the current one.
        let value = if name == "parentID" && value == "" { Value::Null } else { value.clone() };
        fields.insert(name.to_owned(), value);
    }
    Ok(Value::Object(fields))
}

/// In the words of the tools.
fn summary(mission: &Value) -> Value {
    let kept = [
        ("id", "id"),
        ("revision", "revision"),
        ("title", "title"),
        ("status", "status"),
        ("gracefulPause", "gracefulPause"),
        ("template", "playbook"),
        ("parentID", "parent"),
        ("sessionID", "sessionID"),
        ("summary", "summary"),
        ("taskCount", "taskCount"),
        ("schedules", "calendar"),
        ("updatedAt", "updatedAt"),
    ];
    let fields = kept.iter().filter(|(field, _)| !mission[*field].is_null());
    Value::Object(fields.map(|(field, name)| ((*name).to_owned(), mission[*field].clone())).collect())
}

/// The coordinator's tools, then these.
pub(super) fn all_tools() -> Value {
    let text = |description: &str| json!({ "type": "string", "description": description });
    let mut tools = tools();
    let step = &tools[1]["inputSchema"]["properties"]["set"]["items"]["properties"];
    let (playbook, mut profiles) = (step["playbook"]["enum"].clone(), step["profiles"].clone());
    profiles["description"] = json!(
        "Agents and models: { coordinator, roles: { <role>: … } }, each { agent, model: { providerID, id, variant } }"
    );
    let calendar = json!({
        "type": "array",
        "items": { "type": "object", "required": ["name", "kind", "trigger"], "properties": {
            "id": text("Keep it to change an existing rule"),
            "name": text("What it is for"),
            "kind": { "type": "string", "enum": ["mission", "prompt"], "description": "mission does the objective again; prompt adds its own request to it" },
            "prompt": text("The request, for prompt"),
            "enabled": { "type": "boolean" },
            "trigger": { "type": "object", "description": "{ type: \"cron\", cron: \"0 4 * * *\", tz: \"Europe/Paris\" }, { type: \"every\", every: \"2 hours\" } or { type: \"at\", at: \"2027-01-31T09:00\", tz } once" },
            "conditions": { "type": "array", "items": { "type": "object" }, "description": "Launch only when one of these changed since the last look: { kind: \"files-changed\", paths }, { kind: \"branch-commits\", ref }, { kind: \"remote-branch-commits\", provider, host, repository, ref }, { kind: \"repository-activity\", provider, host, repository, event: issue-created | pull-request-opened | pull-request-merged, or activity: issues | pull-requests | releases | all, author }, { kind: \"github-issue\" | \"github-pull-request\" | \"github-security-alert\" | \"github-notification\", repository }. provider is github, gitlab or gitea" }
        } },
        "description": "When the Mission launches by itself. It replaces the whole calendar"
    });
    let fields = json!({
        "title": text("A few words"),
        "objective": text("What must be true at the end, with everything its coordinator needs: it does not see this conversation"),
        "notes": text("Constraints and preferences"),
        "playbook": { "type": "string", "enum": playbook, "description": "How the work is organized" },
        "profiles": profiles,
        "calendar": calendar,
        "parent": text("ID of the Mission it becomes a part of; empty for none"),
    });
    let with = |more: Value| {
        let mut fields = fields.clone();
        fields.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        fields
    };
    let own = [
        json!({
            "name": "list",
            "description": "List the Missions of this project, the latest first, by 50. Pass a mission to read all of it.",
            "inputSchema": { "type": "object", "properties": {
                "mission": text("ID of one Mission"),
                "offset": { "type": "integer", "minimum": 0 }
            } }
        }),
        json!({
            "name": "create",
            "description": "Create a Mission when the user asks for one: long work that a coordinator plans and drives alone, in its own conversation, without questions until the end. It starts at once, unless it has a calendar. For a part of the Mission you coordinate, plan a step with a playbook instead.",
            "inputSchema": { "type": "object", "required": ["title", "objective"], "properties": with(json!({
                "start": { "type": "boolean", "description": "Whether it starts now" },
                "here": { "type": "boolean", "description": "Coordinate it from this conversation instead of a new one" }
            })) }
        }),
        json!({
            "name": "update",
            "description": "Change the given fields of a Mission. The rest stays.",
            "inputSchema": { "type": "object", "required": ["mission", "revision"], "properties": with(json!({
                "mission": text("Its ID"),
                "revision": { "type": "integer", "description": "The one you read: refused if the Mission changed since" },
                "calendar_enabled": { "type": "boolean", "description": "Suspend or resume its calendar" }
            })) }
        }),
        json!({
            "name": "control",
            "description": "Start, pause, resume, stop or delete a Mission and its sub-Missions, when the user asks for it.",
            "inputSchema": { "type": "object", "required": ["mission", "action"], "properties": {
                "mission": text("Its ID"),
                "action": { "type": "string", "enum": ["start", "pause", "resume", "stop", "delete"] },
                "conversations": { "type": "boolean", "description": "On delete, also delete the conversations created for it, except the one that asks" },
                "graceful": { "type": "boolean", "description": "Pause once the work under way is done" }
            } }
        }),
    ];
    tools.as_array_mut().unwrap().extend(own);
    tools
}
