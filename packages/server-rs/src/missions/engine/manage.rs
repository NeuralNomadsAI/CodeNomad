//! What any conversation can do with the Missions of its project: the user asks an agent for a Mission, or to change
//! one. The operations are those of the application.
use std::time::Duration;

use codenomad_missions::tools;
use serde_json::{Map, Value, json};

use super::{Record, rpc};
use crate::{App, Error, missions::v3_rpc, worktrees::ownership};

const TIMEOUT: Duration = Duration::from_secs(10);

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
    let mut input = translate(input, session).map_err(|why| crate::error(axum::http::StatusCode::BAD_REQUEST, &why))?;
    if method == "create" {
        input["fromAgent"] = json!(true);
    } else if method == "update" {
        input["partialProfiles"] = json!(true);
    }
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
            "action" | "graceful" | "message" | "title" | "objective" | "notes" | "profiles" | "start" | "offset"
            | "unattended" => name,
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
        ("unattended", "unattended"),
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
    profiles["description"] =
        json!("{ coordinator, roles: { <role>: … } }, each { agent, model: { providerID, id, variant } }");
    let calendar = json!({
        "type": "array",
        "items": { "type": "object", "required": ["name", "kind", "trigger"], "properties": {
            "id": text("Keep to edit existing rule"),
            "name": text("Rule purpose"),
            "kind": { "type": "string", "enum": ["mission", "prompt"], "description": "mission repeats objective; prompt adds prompt" },
            "prompt": text("Request (for kind=prompt)"),
            "enabled": { "type": "boolean" },
            "trigger": { "type": "object", "description": "{type:\"cron\",cron:\"0 4 * * *\",tz:\"Europe/Paris\"} | {type:\"every\",every:\"2 hours\"} | {type:\"at\",at:\"2027-01-31T09:00\",tz} once" },
            "conditions": { "type": "array", "items": { "type": "object" }, "description": "Run when any changed since last check: {kind:\"files-changed\",paths} | {kind:\"branch-commits\",ref} | {kind:\"remote-branch-commits\",provider,host,repository,ref} | {kind:\"repository-activity\",provider,host,repository,event:issue-created|pull-request-opened|pull-request-merged or activity:issues|pull-requests|releases|all,author} | {kind:\"github-issue\"|\"github-pull-request\"|\"github-security-alert\"|\"github-notification\",repository}; provider: github|gitlab|gitea" }
        } },
        "description": "Schedule rules"
    });
    let own = [
        json!({
            "name": "list",
            "description": "List project Missions (50/page, newest first); pass mission for full details.",
            "inputSchema": { "type": "object", "properties": {
                "mission": text("Mission ID"),
                "offset": { "type": "integer", "minimum": 0 }
            } }
        }),
        json!({
            "name": "create",
            "description": "Create an autonomous Mission when requested (starts now unless scheduled). For a sub-part, plan a playbook step instead.",
            "inputSchema": { "type": "object", "required": ["title", "objective"], "properties": {
                "title": text("Short title"),
                "objective": text("Self-contained goal (coordinator does not see this chat)"),
                "notes": text("Constraints/preferences"),
                "playbook": { "type": "string", "enum": playbook.clone(), "description": "Playbook ID" },
                "profiles": profiles,
                "calendar": calendar,
                "parent": text("Parent Mission ID (empty = none)"),
                "start": { "type": "boolean", "description": "Start now" },
                "here": { "type": "boolean", "description": "Coordinate in this chat" },
                "unattended": { "type": "boolean", "description": "Pause as waiting for user input instead of stalling when unattended" }
            } }
        }),
        json!({
            "name": "update",
            "description": "Patch given fields of a Mission.",
            "inputSchema": { "type": "object", "required": ["mission", "revision"], "properties": {
                "mission": text("Mission ID"),
                "revision": { "type": "integer", "description": "Read revision (refused if stale)" },
                "title": { "type": "string" },
                "objective": { "type": "string" },
                "notes": { "type": "string" },
                "playbook": { "type": "string", "enum": playbook },
                "profiles": { "type": "object", "description": "Same shape as create.profiles" },
                "calendar": { "type": "array", "items": { "type": "object" }, "description": "Replaces whole schedule (same rule shape as create.calendar)" },
                "parent": text("Parent Mission ID (empty clears)"),
                "calendar_enabled": { "type": "boolean", "description": "Pause/resume calendar" },
                "unattended": { "type": "boolean", "description": "Pause as waiting for user input instead of stalling when unattended" }
            } }
        }),
        json!({
            "name": "control",
            "description": "Control any project Mission (including your own paused or interrupted Mission) and its sub-Missions when requested.",
            "inputSchema": { "type": "object", "required": ["mission", "action"], "properties": {
                "mission": text("Mission ID"),
                "action": { "type": "string", "enum": ["start", "pause", "resume", "stop", "delete"] },
                "conversations": { "type": "boolean", "description": "delete: also delete spawned chats (except caller)" },
                "graceful": { "type": "boolean", "description": "pause: wait for running work" },
                "message": text("start/resume: answer or rerun instruction (max 8000 UTF-16 units)")
            } }
        }),
    ];
    tools.as_array_mut().unwrap().extend(own);
    tools
}
