//! `memory/service.ts` + `memory/api.ts`: the preference, authorized targets, the
//! shared UI/agent operation contract and its fenced execution.

use super::model::{self, Code, Entry, MemoryError, Result, Scope, check, fail};
use super::store::{Mutation, Namespace, Store};
use super::{identity, rules};
use crate::{App, Shared};
use serde_json::{Map, Value, json};
use std::sync::LazyLock;
use tokio_util::sync::CancellationToken;

/// The memory repository lives under the settings base, like the reference's.
pub fn store(app: &App) -> Store {
    let events = app.events.clone();
    Store::new(&app.settings.location.base).with_commit_notifier(move || invalidate(&events))
}
fn preference() -> MemoryError {
    fail(Code::Unreadable, "Memory preference is unavailable")
}
fn remote_memory_disabled() -> MemoryError {
    fail(Code::Disabled, "Remote access to memory is disabled")
}
/// `readMemoryEnabled`: absence means disabled; anything but a boolean is unreadable.
pub fn enabled(app: &App) -> Result<bool> {
    match app.settings.raw_config_owner("server").map_err(|_| preference())?.get("memoryEnabled") {
        None => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(preference()),
    }
}

pub async fn enabled_for_ui(app: &App, needs_opt_in: bool, cancel: &CancellationToken) -> Result<bool> {
    if !needs_opt_in {
        return enabled(app);
    }
    let guard = super::lock::acquire(&store(app).directory, Some(cancel)).await?;
    let result =
        if crate::previews::backend::explicitly_enabled(app) { enabled(app) } else { Err(remote_memory_disabled()) };
    guard.release().await?;
    if !crate::previews::backend::explicitly_enabled(app) {
        return Err(remote_memory_disabled());
    }
    result
}

/// `MemoryService.invalidate`: a hint only, without content or identities.
fn invalidate(events: &crate::events::Hub) {
    events.publish(json!({"type":"memory.changed"}));
}

/// `withSettingsLock` + `setEnabled`: config writes share the repository lock.
pub async fn set_enabled(
    app: &App,
    value: bool,
    needs_opt_in: bool,
    cancel: Option<&CancellationToken>,
) -> Result<bool> {
    check(cancel)?;
    let s = store(app);
    super::store::private_dir(&s.base, true)
        .map_err(|_| fail(Code::Unreadable, "Memory configuration is unavailable"))?;
    let guard = super::lock::acquire(&s.directory, cancel).await?;
    let outcome = (|| {
        check(cancel)?;
        // The owner merge starts from the document on disk, preserving external fields.
        let patch = json!({"memoryEnabled": value});
        crate::settings::patch_owner_checked(
            app,
            crate::settings::Kind::Config,
            "server",
            patch.clone(),
            |before, _| crate::settings::check_memory_patch(before, &patch, needs_opt_in),
            || {},
        )
        .map_err(|e| match e {
            crate::settings::Failure::HostOnly => remote_memory_disabled(),
            _ => preference(),
        })?;
        invalidate(&app.events);
        enabled(app)
    })();
    guard.release().await?;
    outcome
}

#[derive(Clone, Debug)]
pub enum Operation {
    List(Scope),
    Read(Scope, String),
    Save { scope: Scope, content: Value, id: Option<String>, revision: Option<String> },
    Delete { scope: Scope, id: String, revision: String },
}
impl Operation {
    fn scope(&self) -> Scope {
        match self {
            Operation::List(s)
            | Operation::Read(s, _)
            | Operation::Save { scope: s, .. }
            | Operation::Delete { scope: s, .. } => *s,
        }
    }
}

fn api_id(v: &str) -> bool {
    static ID: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$").unwrap());
    ID.is_match(v)
}
fn api_revision(v: &str) -> bool {
    v.len() == 64 && v.bytes().all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9'))
}
fn exact(o: &Map<String, Value>, allowed: &[&str]) -> bool {
    o.keys().all(|k| allowed.contains(&k.as_str()))
}

/// `MemoryOperationSchema`.
pub fn parse_operation(value: &Value) -> Option<Operation> {
    let o = value.as_object()?;
    let scope = Scope::parse(o.get("scope")?.as_str()?)?;
    match o.get("action")?.as_str()? {
        "list" if exact(o, &["action", "scope"]) => Some(Operation::List(scope)),
        "read" if exact(o, &["action", "scope", "query"]) => {
            let q = o.get("query")?.as_str()?;
            (1..=200).contains(&model::points(q)).then(|| Operation::Read(scope, q.to_owned()))
        }
        "save" if exact(o, &["action", "scope", "content", "id", "revision"]) => {
            let c = o.get("content")?.as_object()?;
            if !exact(c, &["title", "type", "text"])
                || !c.get("title")?.is_string()
                || !c.get("text")?.is_string()
                || !matches!(c.get("type")?.as_str()?, "fact" | "preference" | "reference")
            {
                return None;
            }
            let id = match o.get("id") {
                None => None,
                Some(v) => Some(v.as_str().filter(|s| api_id(s))?.to_owned()),
            };
            let revision = match o.get("revision") {
                None => None,
                Some(v) => Some(v.as_str().filter(|s| api_revision(s))?.to_owned()),
            };
            Some(Operation::Save { scope, content: Value::Object(c.clone()), id, revision })
        }
        "delete" if exact(o, &["action", "scope", "id", "revision"]) => {
            let id = o.get("id")?.as_str().filter(|s| api_id(s))?.to_owned();
            let revision = o.get("revision")?.as_str().filter(|s| api_revision(s))?.to_owned();
            Some(Operation::Delete { scope, id, revision })
        }
        _ => None,
    }
}
/// `MemoryContextSchema`.
pub fn parse_context(value: &Value) -> Option<(String, Option<String>)> {
    let o = value.as_object().filter(|o| exact(o, &["workspaceId", "directory"]))?;
    let w = o.get("workspaceId")?.as_str().filter(|s| (1..=200).contains(&model::points(s)))?.to_owned();
    let d = match o.get("directory") {
        None => None,
        Some(v) => Some(v.as_str().filter(|s| (1..=4096).contains(&model::points(s)))?.to_owned()),
    };
    Some((w, d))
}

#[derive(Clone)]
pub enum Target {
    Ui(Option<Value>),
    Session(String),
}

/// `uiTarget`: the opened record, then its authorized execution-host directory.
pub async fn ui_target(app: &App, context: &Option<Value>) -> Result<String> {
    let (workspace, directory) = context
        .as_ref()
        .and_then(parse_context)
        .ok_or_else(|| fail(Code::Invalid, "An authorized project context is required"))?;
    let w = app.workspace(&workspace).map_err(|_| fail(Code::Invalid, "Project is unavailable"))?;
    let wanted = directory.unwrap_or_else(|| w.path.to_string_lossy().into_owned());
    let owned = crate::worktrees::ownership::resolve(app, &w, &wanted).await;
    match owned {
        Some(o) if app.workspace(&workspace).is_ok() => Ok(o.directory),
        _ => Err(fail(Code::Invalid, "Project location is not owned")),
    }
}

/// `sessionTarget`: the native session's location, owned by one opened workspace.
pub async fn session_target(app: &App, session: &str) -> Result<String> {
    if session.is_empty() || session.encode_utf16().count() > 200 {
        return Err(fail(Code::Invalid, "Invalid session"));
    }
    let record = crate::opencode::session_record(app, session)
        .await
        .map_err(|_| fail(Code::Unreadable, "Memory session is unavailable"))?;
    let not_owned = || fail(Code::Invalid, "Session location is not owned");
    let location =
        record.get("location").filter(|l| l.is_object() && l.get("workspaceID").is_none()).ok_or_else(not_owned)?;
    let directory = location["directory"].as_str().ok_or_else(not_owned)?;
    crate::worktrees::ownership::resolve_session_directory(app, directory).await.ok_or_else(not_owned)
}

async fn target(app: &App, t: &Target) -> Result<String> {
    match t {
        Target::Ui(c) => ui_target(app, c).await,
        Target::Session(s) => session_target(app, s).await,
    }
}

async fn namespace(
    app: &App,
    op: &Operation,
    t: &Target,
    agent: bool,
    cancel: Option<&CancellationToken>,
) -> Result<Namespace> {
    check(cancel)?;
    // Even global agent calls must have a current native owner.
    let authorized = if agent || op.scope() == Scope::Project { Some(target(app, t).await?) } else { None };
    check(cancel)?;
    if op.scope() == Scope::Global {
        return Ok(Namespace::Global);
    }
    let directory = authorized.expect("project target");
    let project = identity::resolve(&directory).await?;
    check(cancel)?;
    if target(app, t).await? != directory {
        return Err(fail(Code::Conflict, "Memory project changed"));
    }
    Ok(Namespace::Project(project))
}

async fn revalidate_target(
    app: &App,
    op: &Operation,
    t: &Target,
    agent: bool,
    mutation: bool,
    ns: &Namespace,
    cancel: Option<&CancellationToken>,
) -> Result<()> {
    check(cancel)?;
    let current = namespace(app, op, t, agent, cancel).await?;
    check(cancel)?;
    if &current != ns {
        return Err(fail(Code::Conflict, "Memory project changed"));
    }
    if (agent || mutation) && !enabled(app)? {
        return Err(fail(Code::Disabled, "Memory is disabled"));
    }
    Ok(())
}

pub async fn execute(
    app: &Shared,
    input: &Value,
    t: Target,
    needs_opt_in: bool,
    cancel: Option<&CancellationToken>,
) -> Result<Value> {
    check(cancel)?;
    let op = parse_operation(input).ok_or_else(|| fail(Code::Invalid, "Invalid memory operation"))?;
    let session = match &t {
        Target::Session(s) => Some(s.clone()),
        Target::Ui(_) => None,
    };
    let agent = session.is_some();
    if let Operation::Save { id, revision, .. } = &op
        && (if id.is_none() { revision.is_some() || !agent } else { revision.is_none() })
    {
        return Err(fail(Code::Invalid, "Editing memory requires its ID and revision"));
    }
    let ns = namespace(app, &op, &t, agent, cancel).await?;
    check(cancel)?;
    if agent && !enabled(app)? {
        return Err(fail(Code::Disabled, "Memory is disabled"));
    }
    let mutation = matches!(op, Operation::Save { .. } | Operation::Delete { .. });
    let mut s = store(app);
    if needs_opt_in {
        let app = app.clone();
        s = s.with_access_check(move || {
            if crate::previews::backend::explicitly_enabled(&app) { Ok(()) } else { Err(remote_memory_disabled()) }
        });
        s.check_access()?;
    }
    if let Operation::List(_) | Operation::Read(..) = &op {
        // Captured before the read: a concurrent later write stays unread next visit.
        let observed = crate::now();
        let all = s.list_for_ui(&ns, cancel).await?;
        check(cancel)?;
        let entries: Vec<(Entry, bool)> = if agent { all.into_iter().filter(|(_, f)| !f).collect() } else { all };
        let writable = if !agent && matches!(op, Operation::List(_)) && enabled(app)? && entries.iter().any(|(_, f)| !f)
        {
            s.cleanup_writable(&ns, cancel).await
        } else {
            false
        };
        revalidate_target(app, &op, &t, agent, mutation, &ns, cancel).await?;
        s.check_access()?;
        if let Operation::List(_) = op {
            if agent {
                return Ok(json!({"entries": entries.iter().map(|(e, _)| model::header(e)).collect::<Vec<_>>()}));
            }
            let usable = enabled(app)? && writable;
            return Ok(json!({"entries": entries.iter().map(|(e, f)| model::reviewed(e, *f)).collect::<Vec<_>>(),
                "scopeKey": ns.key(), "observedAt": observed, "cleanupWritable": usable}));
        }
        let Operation::Read(_, query) = &op else { unreachable!() };
        let found =
            entries.iter().find(|(e, _)| &e.id == query).or_else(|| entries.iter().find(|(e, _)| &e.title == query));
        return Ok(
            json!({"entry": found.map(|(e, f)| if agent { model::versioned(e) } else { model::reviewed(e, *f) })}),
        );
    }
    let scope = op.scope();
    let decide_app = app.clone();
    let decide_op = op.clone();
    let decide_t = t.clone();
    let decide_ns = ns.clone();
    let decide_cancel = cancel.cloned();
    let decide_store = s.clone();
    let result = s
        .mutate(&ns, cancel, move |entries| async move {
            revalidate_target(&decide_app, &decide_op, &decide_t, agent, mutation, &decide_ns, decide_cancel.as_ref())
                .await?;
            let (id, revision) = match &decide_op {
                Operation::Save { id, revision, .. } => (id.clone(), revision.clone()),
                Operation::Delete { id, revision, .. } => (Some(id.clone()), Some(revision.clone())),
                _ => (None, None),
            };
            let existing = id.as_ref().and_then(|id| entries.iter().find(|e| &e.id == id)).cloned();
            let stale = id.is_some() && existing.as_ref().is_none_or(|e| Some(model::revision(e)) != revision);
            let conflict = || fail(Code::Conflict, "Memory changed; read it again before retrying");
            if stale && (existing.is_none() || matches!(decide_op, Operation::Delete { .. })) {
                return Err(conflict());
            }
            if agent && existing.as_ref().is_some_and(rules::flagged) {
                return Err(fail(Code::Conflict, "Memory entry requires human review"));
            }
            if let Operation::Delete { id, .. } = &decide_op {
                return Ok(Mutation::Delete(id.clone(), json!({"deleted": true})));
            }
            let Operation::Save { content, .. } = &decide_op else { unreachable!() };
            let provenance =
                session.clone().or_else(|| existing.as_ref().map(|e| e.session_id.clone())).unwrap_or_default();
            match rules::decide(scope, &entries, content, &provenance, id.as_deref(), &crate::now()) {
                Ok(entry) => {
                    let result =
                        json!({"id": entry.id, "revision": model::revision(&entry), "flagged": rules::flagged(&entry)});
                    if entries.contains(&entry) && decide_store.is_committed(&decide_ns, &entry).await? {
                        Ok(Mutation::Unchanged(result))
                    } else if stale {
                        Err(conflict())
                    } else {
                        Ok(Mutation::Save(entry, result))
                    }
                }
                Err(_) if stale => Err(conflict()),
                Err(e) if agent && e.code == Code::Full => Err(MemoryError {
                    code: Code::Full,
                    message: "Memory is full. Merge or delete entries before retrying.",
                    titles: Some(rules::for_agent(&entries).into_iter().map(|e| e.title).collect()),
                }),
                Err(e) => Err(e),
            }
        })
        .await?;
    // Saves acknowledge the Git result admitted by the locked ownership check.
    if matches!(op, Operation::Delete { .. }) {
        revalidate_target(app, &op, &t, agent, mutation, &ns, cancel).await?;
    }
    check(cancel)?;
    Ok(result)
}

/// `executeUI`: list results also carry the authorized cleanup directory.
pub async fn execute_ui(
    app: &Shared,
    input: &Value,
    context: Option<Value>,
    needs_opt_in: bool,
    cancel: Option<&CancellationToken>,
) -> Result<Value> {
    check(cancel)?;
    let listing = context.is_some() && matches!(parse_operation(input), Some(Operation::List(_)));
    let cleanup = if listing { Some(ui_target(app, &context).await?) } else { None };
    let mut result = execute(app, input, Target::Ui(context.clone()), needs_opt_in, cancel).await?;
    if let Some(directory) = cleanup {
        if ui_target(app, &context).await? != directory {
            return Err(fail(Code::Conflict, "Memory project changed"));
        }
        check(cancel)?;
        if needs_opt_in && !crate::previews::backend::explicitly_enabled(app) {
            return Err(remote_memory_disabled());
        }
        result["cleanupDirectory"] = json!(directory);
    }
    Ok(result)
}

pub type Titles = Vec<(Scope, Vec<(String, String)>)>;

/// `sessionTitles`: both safe scope projections, `None` while disabled.
pub async fn session_titles(app: &App, session: &str) -> Result<Option<Titles>> {
    let target = session_target(app, session).await?;
    if !enabled(app)? {
        return Ok(None);
    }
    let s = store(app);
    let mut scopes: Titles = Vec::new();
    let mut project_id = None;
    for scope in [Scope::Global, Scope::Project] {
        let read = async {
            let ns = match scope {
                Scope::Global => Namespace::Global,
                Scope::Project => {
                    let id = identity::resolve(&target).await?;
                    project_id = Some(id.clone());
                    Namespace::Project(id)
                }
            };
            s.list(&ns, None).await
        };
        // An unreadable scope stays absent, rather than looking empty.
        if let Ok(entries) = read.await {
            scopes.push((scope, entries.into_iter().map(|e| (e.title, e.kind)).collect()));
        }
    }
    let current = session_target(app, session).await?;
    if current != target {
        return Err(fail(Code::Conflict, "Memory session moved"));
    }
    if let Some(id) = project_id
        && identity::resolve(&current).await? != id
    {
        return Err(fail(Code::Conflict, "Memory project changed"));
    }
    if session_target(app, session).await? != target {
        return Err(fail(Code::Conflict, "Memory session moved"));
    }
    Ok(if enabled(app)? { Some(scopes) } else { None })
}
