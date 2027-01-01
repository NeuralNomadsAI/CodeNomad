//! Answers the application for the Missions of this server: the methods and shapes behind every route and view.
use axum::http::{Method, StatusCode as Status};
use codenomad_missions::{
    Edit, Execution, Mission, NewMission, Owed, PauseReason, ProfileChoices, Profiles, Rule, StepEdit, Store, Trigger,
    check, check_execution, choices_from_partial_json, continue_text, document, known_playbook, listed,
    merge_partial_coordinator, merge_partial_profiles, partial_touches_roles, resolve_profiles, session_id,
    validate_choices,
};
use serde::Deserialize;
use serde_json::{Value, json};

use std::sync::Arc;

use super::{
    Record, changes, guide, now, observe,
    project_scope::{ProjectScope, filter_owned_missions, owns_mission},
    stop::{interrupt, send},
    sync_profile, with,
};
use crate::{App, Error, error, git::signals, host::log_file, missions::v3_rpc::OpenedWorkspace};

const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const PAGE: usize = 50;

type Reply = Result<Value, Error>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Create {
    title: String,
    objective: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    template: Option<String>,
    profiles: Option<Value>,
    profile_choices: Option<ProfileChoices>,
    #[serde(default)]
    from_agent: bool,
    #[serde(rename = "sessionID")]
    session: Option<String>,
    #[serde(rename = "parentID")]
    parent: Option<String>,
    start: Option<bool>,
    #[serde(default)]
    schedules: Vec<Rule>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Update {
    title: Option<String>,
    objective: Option<String>,
    notes: Option<String>,
    template: Option<String>,
    profiles: Option<Value>,
    profile_choices: Option<ProfileChoices>,
    expected_coordinator: Option<Execution>,
    expected_resolved_coordinator: Option<Execution>,
    #[serde(default)]
    partial_profiles: bool,
    #[serde(default)]
    preserve_unchanged_profiles: bool,
    schedules: Option<Vec<Rule>>,
    schedule_enabled: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateStep {
    step_key: String,
    title: Option<String>,
    brief: Option<String>,
    role: Option<String>,
}

pub(in crate::missions) async fn call(
    app: &App,
    record: &Record,
    opened: &OpenedWorkspace,
    asker: &[String],
    method: &str,
    input: Value,
) -> Reply {
    let request = Request { app, record, opened, asker, seen: input["expectedRevision"].as_i64() };
    let reply = request.answer(method, input).await;
    changes::publish(app, record).await;
    reply
}

struct Request<'a> {
    app: &'a App,
    record: &'a Record,
    opened: &'a OpenedWorkspace,
    /// The conversation that asks, then those above it. Empty for the application.
    asker: &'a [String],
    /// The revision the user decided from.
    seen: Option<i64>,
}

impl Request<'_> {
    async fn answer(&self, method: &str, input: Value) -> Reply {
        let scope = self.prepare_scope().await?;
        match method {
            "inventory" => self.inventory(&input, &scope).await,
            "summaries" => {
                let mut missions = self.all(listed, &scope).await?;
                // The newest first.
                missions.reverse();
                Ok(json!({ "missions": missions }))
            }
            "list" => {
                let documents = self.all(document, &scope).await?;
                let missions: Vec<_> = documents
                    .iter()
                    .map(|mission| json!({ "mission": mission, "rollup": rollup(&mission["id"], &documents) }))
                    .collect();
                Ok(json!({ "missions": missions }))
            }
            "create" => self.create(parse(input)?, &scope).await,
            _ => {
                let id = input["missionID"].as_str().unwrap_or_default().to_owned();
                // Refuses a Mission of another project before anything else.
                let mission = self.owned(&id, &scope).await?;
                match method {
                    "document" => self.told(mission).await,
                    "get" => {
                        let documents = self.all(document, &scope).await?;
                        let tree = tree(&mission.id, &documents);
                        Ok(json!({
                            "mission": self.read(mission.id.clone()).await?,
                            "tree": tree,
                            "rollup": rollup(&json!(mission.id), &documents),
                        }))
                    }
                    "update" => {
                        // Absent keeps the parent, null leaves it.
                        let parent = input.get("parentID").map(|parent| parent.as_str().map(str::to_owned));
                        self.update(id, parent, parse(input)?, &scope).await
                    }
                    "update_step" => self.update_step(id, parse(input)?).await,
                    "delete" => {
                        self.delete(mission, input["deleteManagedSessions"] == true || input["deleteSessions"] == true)
                            .await
                    }
                    "control" => match input["action"].as_str() {
                        Some("start") => self.start(id).await,
                        Some("pause") => self.pause(mission, input["graceful"] == true).await,
                        Some("resume") => self.resume(mission).await,
                        Some("stop") => self.stop(mission).await,
                        _ => Err(error(Status::BAD_REQUEST, "Invalid Mission control action")),
                    },
                    _ => Err(error(Status::NOT_FOUND, "Unknown Mission operation")),
                }
            }
        }
    }

    async fn prepare_scope(&self) -> Result<Arc<ProjectScope>, Error> {
        let project = self.opened.project.clone();
        let (same_dirs, other_dirs) = self.with(move |store| store.root_directories(&project)).await?;
        let (canonical, dir) = (self.opened.canonical.clone(), self.opened.dir.clone());
        let (scope, needs_reattach) = tokio::task::spawn_blocking(move || {
            let mut scope = ProjectScope::from_opened(&canonical, &dir);
            scope.precheck(&same_dirs);
            scope.precheck(&other_dirs);
            let needs_reattach = other_dirs.iter().any(|dir| scope.owns_prechecked(dir));
            (Arc::new(scope), needs_reattach)
        })
        .await
        .map_err(|_| error(Status::INTERNAL_SERVER_ERROR, "Failed to inspect project directory"))?;
        if needs_reattach {
            let (project, check) = (self.opened.project.clone(), Arc::clone(&scope));
            let moved =
                self.with(move |store| store.reattach_project(&project, |dir| check.owns_prechecked(dir))).await?;
            if moved > 0 {
                log_file::info(
                    "missions",
                    &format!(
                        "Reattached {moved} Mission(s) to project {} for {}",
                        self.opened.project, self.opened.canonical
                    ),
                );
            }
        }
        Ok(scope)
    }

    async fn with<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Store) -> codenomad_missions::Result<T> + Send + 'static,
    ) -> Result<T, Error> {
        with(self.record, work).await.map_err(refused)
    }

    async fn owned(&self, id: &str, scope: &Arc<ProjectScope>) -> Result<Mission, Error> {
        let (id, project, scope) = (id.to_owned(), self.opened.project.clone(), Arc::clone(scope));
        self.with(move |store| {
            let mission = store.mission(&id)?;
            if mission.project != project || !owns_mission(store, &scope, &mission)? {
                return Err(codenomad_missions::Error::NotFound(format!("Mission {id}")));
            }
            Ok(mission)
        })
        .await
    }

    async fn read(&self, id: String) -> Reply {
        let canonical = self.opened.canonical.clone();
        self.with(move |store| document(store, &store.mission(&id)?, &canonical)).await
    }

    /// Every Mission of the project, the oldest first.
    async fn all(
        &self,
        read: fn(&Store, &Mission, &str) -> codenomad_missions::Result<Value>,
        scope: &Arc<ProjectScope>,
    ) -> Result<Vec<Value>, Error> {
        let (project, canonical, scope) =
            (self.opened.project.clone(), self.opened.canonical.clone(), Arc::clone(scope));
        self.with(move |store| {
            let missions = filter_owned_missions(store, &scope, store.missions(&project)?)?;
            missions.iter().map(|mission| read(store, mission, &canonical)).collect()
        })
        .await
    }

    /// One Mission, with what its coordinator conversation used so far.
    async fn told(&self, mission: Mission) -> Reply {
        let mut document = self.read(mission.id).await?;
        if document.get("autonomy").is_some() {
            let tokens = match &mission.session {
                Some(session) => self.tokens(session).await,
                None => None,
            };
            match tokens {
                Some(tokens) => document["autonomy"]["tokens"] = json!(tokens),
                // An unknown use is not zero.
                None => drop(document.as_object_mut().and_then(|fields| fields.remove("autonomy"))),
            }
        }
        Ok(json!({ "mission": document }))
    }

    async fn tokens(&self, session: &str) -> Option<u64> {
        let record = self.session(session).await.ok()?;
        let tokens = &record["tokens"];
        let count = |value: &Value| value.as_f64().map(|n| n as u64);
        Some(count(&tokens["input"])? + count(&tokens["output"])? + count(&tokens["reasoning"]).unwrap_or(0))
    }

    async fn session(&self, session: &str) -> Reply {
        crate::opencode::session_record_with_timeout_at(self.app, &self.opened.endpoint, session, TIMEOUT).await
    }

    async fn inventory(&self, input: &Value, scope: &Arc<ProjectScope>) -> Reply {
        use codenomad_missions::Status::{Completed, Failed, Stopped};
        let calendars = input["view"] == "calendars";
        let wanted = input["missionID"].as_str().map(str::to_owned);
        let offset = input["offset"].as_u64().unwrap_or(0) as usize;
        let (project, canonical, scope) =
            (self.opened.project.clone(), self.opened.canonical.clone(), Arc::clone(scope));
        self.with(move |store| {
            let mut missions = filter_owned_missions(store, &scope, store.missions(&project)?)?;
            missions.retain(|mission| {
                wanted.as_ref().is_none_or(|id| mission.id == *id)
                    && !(calendars && matches!(mission.status, Completed | Failed | Stopped))
            });
            if calendars {
                let mut scheduled = Vec::new();
                for mission in missions {
                    // A calendar of blank rules has nothing to show.
                    if store.calendar(&mission.id)?.iter().any(|line| !line.rule.trigger.blank()) {
                        scheduled.push(mission);
                    }
                }
                missions = scheduled;
            }
            // The newest first.
            missions.reverse();
            let order: Vec<_> = missions.iter().map(|mission| json!([mission.id, mission.revision])).collect();
            let page = missions.iter().skip(offset).take(PAGE);
            let page = page.map(|mission| Ok(row(document(store, mission, &canonical)?)));
            Ok(json!({
                "order": crate::missions::v2_compat::utf16_digest(&json!(order).to_string()),
                "total": missions.len(),
                "missions": page.collect::<codenomad_missions::Result<Vec<_>>>()?,
            }))
        })
        .await
    }

    async fn create(&self, input: Create, scope: &Arc<ProjectScope>) -> Reply {
        let playbook = input.template.unwrap_or_else(|| "custom".to_owned());
        let defaults = sync_profile::read_defaults(self.app);
        let (profiles, profile_choices) = match input.profile_choices {
            Some(choices) => {
                validate_choices(&playbook, &choices).map_err(refused)?;
                (resolve_profiles(&playbook, &defaults, &choices), Some(choices))
            }
            None if input.from_agent => {
                let choices = match input.profiles.as_ref() {
                    Some(raw) => choices_from_partial_json(&playbook, raw).map_err(refused)?,
                    None => ProfileChoices::default(),
                };
                (resolve_profiles(&playbook, &defaults, &choices), Some(choices))
            }
            None if input.profiles.is_none() => {
                let choices = ProfileChoices::default();
                (resolve_profiles(&playbook, &defaults, &choices), Some(choices))
            }
            None => (parse::<Profiles>(input.profiles.unwrap())?, None),
        };
        check(&playbook, &profiles).map_err(refused)?;
        check_conditions(&input.schedules)?;
        if let Some(session) = &input.session {
            let (_, _, record) =
                crate::direct::delivery::verify_owned_session_at(self.app, &self.opened.endpoint, session).await?;
            let session_dir = record["location"]["directory"].as_str().unwrap_or_default().to_owned();
            let check_scope = Arc::clone(scope);
            let allowed = tokio::task::spawn_blocking(move || check_scope.owns_directory(&session_dir))
                .await
                .map_err(|_| error(Status::INTERNAL_SERVER_ERROR, "Failed to inspect conversation directory"))?;
            if !allowed {
                return Err(error(Status::BAD_REQUEST, "This conversation belongs to another project"));
            }
            // A subagent could not delegate its steps.
            if record["parentID"].is_string() {
                return Err(error(Status::BAD_REQUEST, "A subagent conversation cannot coordinate a Mission"));
            }
        }
        let new = NewMission {
            project: self.opened.project.clone(),
            parent: input.parent,
            title: input.title,
            objective: input.objective,
            notes: input.notes,
            playbook,
            profiles,
            profile_choices,
            directory: self.opened.dir.clone(),
            session: input.session,
            calendar: input.schedules,
        };
        let scheduled = new.calendar.iter().any(|rule| rule.enabled);
        let start = input.start.unwrap_or(!scheduled);
        let scope = Arc::clone(scope);
        let id = self
            .with(move |store| {
                if let Some(parent_id) = new.parent.as_deref() {
                    let parent = store.mission(parent_id)?;
                    if parent.project != new.project || !owns_mission(store, &scope, &parent)? {
                        return Err(codenomad_missions::Error::Conflict(
                            "A sub-Mission belongs to the project of its parent".into(),
                        ));
                    }
                }
                let mission = store.create(&new, now())?;
                if start {
                    let parent =
                        mission.parent.as_ref().map(|parent| store.current_pass(parent)).transpose()?.flatten();
                    match parent.filter(|pass| pass.paused.is_none() && !scheduled) {
                        // Its parent is at work, and gets the result.
                        Some(pass) => drop(store.start_child(&pass.id, &mission.id, &mission.id, now())?),
                        None => drop(store.open_pass(&mission.id, &manual(), now())?),
                    }
                }
                Ok(mission.id)
            })
            .await?;
        self.read(id).await
    }

    async fn update(
        &self,
        id: String,
        parent: Option<Option<String>>,
        input: Update,
        scope: &Arc<ProjectScope>,
    ) -> Reply {
        check_conditions(input.schedules.as_deref().unwrap_or_default())?;
        let seen = self.seen;
        let changed = id.clone();
        let (current, current_choices, dedicated) = self
            .with(move |store| {
                let current = store.at_revision(&changed, seen)?;
                let choices = store.profile_choices(&changed)?;
                let dedicated = store.dedicated_session(&changed)?;
                Ok((current, choices, dedicated))
            })
            .await?;
        let unknown = input.template.is_none() && !known_playbook(&current.playbook);
        let named_unknown = unknown && !current.playbook.trim().is_empty();
        let playbook = match &input.template {
            Some(template) => template.clone(),
            None if unknown => "custom".to_owned(),
            None => current.playbook.clone(),
        };
        let had_profile_choices = input.profile_choices.is_some();
        let (next_profiles, next_choices, profiles_touched, keep_unknown) =
            match (input.profile_choices, input.profiles) {
                (Some(choices), _) => {
                    validate_choices(&playbook, &choices).map_err(refused)?;
                    let defaults = sync_profile::read_defaults(self.app);
                    let resolved = resolve_profiles(&playbook, &defaults, &choices);
                    if let Some(expected) = &input.expected_resolved_coordinator
                        && *expected != resolved.coordinator
                    {
                        return Err((
                            Status::CONFLICT,
                            axum::Json(json!({
                                "error": "Mission defaults changed since the form opened",
                                "code": "profiles-stale",
                            })),
                        ));
                    }
                    (Some(resolved), Some(Some(choices)), true, false)
                }
                (None, Some(raw)) if input.partial_profiles => {
                    let keep = named_unknown && !partial_touches_roles(&raw);
                    let (merged, merged_choices) = if keep {
                        merge_partial_coordinator(&current.profiles, &raw, current_choices.as_ref())
                    } else {
                        merge_partial_profiles(&playbook, &current.profiles, &raw, current_choices.as_ref())
                    }
                    .map_err(refused)?;
                    (Some(merged), merged_choices.map(Some), true, keep)
                }
                (None, Some(raw)) => {
                    let parsed = parse::<Profiles>(raw)?;
                    if input.preserve_unchanged_profiles
                        && input.expected_coordinator.is_none()
                        && (playbook == current.playbook || unknown)
                        && parsed == current.profiles
                    {
                        (None, None, false, false)
                    } else {
                        let keep = named_unknown && parsed.roles == current.profiles.roles;
                        (Some(parsed), Some(None), true, keep)
                    }
                }
                (None, None) => (None, None, false, false),
            };
        if input.template.is_some() || profiles_touched {
            let target = next_profiles.as_ref().unwrap_or(&current.profiles);
            if keep_unknown { check_execution(&target.coordinator) } else { check(&playbook, target) }
                .map_err(refused)?;
        }
        let live = if profiles_touched
            && dedicated
            && let Some(session) = current.session.as_deref()
            && let Some(expected) = &input.expected_coordinator
        {
            let record = self.session(session).await?;
            let live = sync_profile::session_selection(&record);
            if live != *expected {
                return Err((
                    Status::CONFLICT,
                    axum::Json(json!({
                        "error": "Coordinator session selection changed since the form opened",
                        "code": "session-selection-stale",
                    })),
                ));
            }
            Some(live)
        } else {
            None
        };
        let resolved_coord = next_profiles.as_ref().map(|p| &p.coordinator).unwrap_or(&current.profiles.coordinator);
        let sync_coordinator = if !profiles_touched {
            None
        } else if !dedicated || resolved_coord.is_empty() {
            Some(false)
        } else {
            match live {
                Some(live) => Some(live != *resolved_coord),
                None if had_profile_choices => Some(true),
                None if input.partial_profiles => (*resolved_coord != current.profiles.coordinator).then_some(true),
                None => Some(false),
            }
        };
        let (changed, project, scope) = (id.clone(), self.opened.project.clone(), Arc::clone(scope));
        self.with(move |store| {
            if let Some(Some(parent_id)) = &parent {
                let target = store.mission(parent_id)?;
                if target.project != project || !owns_mission(store, &scope, &target)? {
                    return Err(codenomad_missions::Error::Conflict(
                        "A sub-Mission belongs to the project of its parent".into(),
                    ));
                }
            }
            let edit = Edit {
                title: input.title,
                objective: input.objective,
                notes: input.notes,
                playbook: input
                    .template
                    .or_else(|| (profiles_touched && unknown && !keep_unknown).then(|| "custom".to_owned())),
                profiles: next_profiles,
                profile_choices: next_choices,
                sync_coordinator,
                calendar: input.schedules,
                suspended: input.schedule_enabled.map(|enabled| !enabled),
                parent,
            };
            store.edit(&changed, seen, &edit, now())
        })
        .await?;
        self.read(id).await
    }

    async fn update_step(&self, id: String, input: UpdateStep) -> Reply {
        let seen = self.seen;
        let changed = id.clone();
        let edit = StepEdit { title: input.title, brief: input.brief, role: input.role };
        with(self.record, move |store| store.edit_step(&changed, seen, &input.step_key, &edit, now())).await.map_err(
            |err| match err {
                codenomad_missions::Error::NotFound(message) => {
                    (Status::NOT_FOUND, axum::Json(json!({ "error": message, "code": "step-not-found" })))
                }
                codenomad_missions::Error::Conflict(message) => {
                    (Status::CONFLICT, axum::Json(json!({ "error": message, "code": "step-not-editable" })))
                }
                other => refused(other),
            },
        )?;
        self.read(id).await
    }

    async fn affected(&self, id: String) -> Reply {
        Ok(json!({ "affectedIDs": [id.clone()], "mission": self.read(id).await? }))
    }

    async fn start(&self, id: String) -> Reply {
        let (seen, started) = (self.seen, id.clone());
        self.with(move |store| {
            store.at_revision(&started, seen)?;
            store.open_pass(&started, &manual(), now())
        })
        .await?;
        self.affected(id).await
    }

    async fn pause(&self, mission: Mission, graceful: bool) -> Reply {
        let (seen, id, asker) = (self.seen, mission.id.clone(), self.asker.to_vec());
        let reason = if graceful { PauseReason::Graceful } else { PauseReason::User };
        let pending = self
            .with(move |store| {
                store.at_revision(&id, seen)?;
                let Some(pass) = store.current_pass(&id)? else {
                    store.suspend(&id, true, now())?;
                    return Ok(None);
                };
                let current = store.mission(&id)?;
                let active =
                    current.status == codenomad_missions::Status::Running || pass.paused == Some(PauseReason::Graceful);
                if !active {
                    store.pause_and_halt(&pass.id, reason, false, now())?;
                    return Ok(None);
                }
                let at_work = store.at_work(&pass.id)?;
                let session = at_work.then(|| current.session.clone().unwrap_or_else(|| session_id(&pass.id)));
                let mark =
                    !graceful && at_work && current.session.as_ref().is_some_and(|session| !asker.contains(session));
                store.pause_and_halt(&pass.id, reason, mark, now())?;
                Ok(session.filter(|_| !graceful).map(|session| (pass.id, session, mark)))
            })
            .await?;
        // Paused first: from here the engine sends nothing, and what follows only stops what already runs.
        if let Some((pass, session, mark)) = pending {
            self.interrupt_or_keep_halt(&mission.id, pass, &session, mark).await?;
        }
        self.affected(mission.id).await
    }

    /// Resumes a Mission, and the sub-Missions paused with it.
    async fn resume(&self, mission: Mission) -> Reply {
        let (seen, id, session) = (self.seen, mission.id.clone(), mission.session);
        let known = id.clone();
        let mut passes = self
            .with(move |store| match store.current_pass(&known)? {
                Some(pass) => Ok([store.held(&pass.id)?, vec![(pass.id, session)]].concat()),
                None => Ok(vec![]),
            })
            .await?;
        // The stop that follows the pause would pause each of them again: the turn owed for it is saved with the resume.
        let mut stops = Vec::new();
        for (pass, session) in passes.drain(..) {
            let stop = match &session {
                Some(session) => {
                    let cancel = tokio_util::sync::CancellationToken::new();
                    match observe::latest_stop(self.app, &self.opened.endpoint, &cancel, session).await {
                        Ok(stop) => stop,
                        // The engine then closes the pass and says so.
                        Err(observe::Unread::Gone) => None,
                        Err(_) => return Err(error(Status::SERVICE_UNAVAILABLE, "OpenCode unavailable")),
                    }
                }
                None => None,
            };
            stops.push((pass, session, stop));
        }
        self.with(move |store| {
            store.at_revision(&id, seen)?;
            let Some(open) = store.current_pass(&id)? else {
                return store.suspend(&id, false, now());
            };
            // The Mission comes last: after a crash it is still paused, and resuming it again finishes the job.
            let held = store.held(&open.id)?;
            for (pass, session, stop) in &stops {
                if *pass != open.id && !held.iter().any(|(held, _)| held == pass) {
                    continue;
                }
                let owed = stop.as_ref().zip(session.as_ref());
                let owed =
                    owed.map(|(stop, session)| Owed { session, stop: &stop.id, text: continue_text(0), failures: 0 });
                store.resume(pass, owed.as_ref(), now())?;
            }
            Ok(())
        })
        .await?;
        self.affected(mission.id).await
    }

    async fn stop(&self, mission: Mission) -> Reply {
        let (seen, id, asker) = (self.seen, mission.id.clone(), self.asker.to_vec());
        let pending = self
            .with(move |store| {
                store.at_revision(&id, seen)?;
                let current = store.mission(&id)?;
                let pass = store.current_pass(&id)?;
                let mark = current.session.as_ref().is_some_and(|session| !asker.contains(session));
                store.stop_and_halt(&id, mark, now())?;
                // Checked after `close` drops unsent turns, matching what `stop_and_halt` marked.
                let at_work = pass.as_ref().map(|pass| store.at_work(&pass.id)).transpose()? == Some(true);
                let session = current.session.filter(|_| at_work);
                Ok(pass.zip(session).map(|(pass, session)| (pass.id, session, mark)))
            })
            .await?;
        if let Some((pass, session, mark)) = pending {
            self.interrupt_or_keep_halt(&mission.id, pass, &session, mark).await?;
        }
        self.affected(mission.id).await
    }

    async fn interrupt_or_keep_halt(
        &self,
        mission: &str,
        pass: String,
        session: &str,
        mark: bool,
    ) -> Result<(), Error> {
        match interrupt(self.app, &self.opened.endpoint, session, self.asker).await {
            Ok(()) if mark => {
                if let Err((_, body)) = self.with(move |store| store.halted(&pass)).await {
                    let err = body["error"].as_str().unwrap_or_default();
                    log_file::warn("missions", &format!("Mission {mission} halt flag stays set: {err}"));
                }
                Ok(())
            }
            Ok(()) => Ok(()),
            Err(_) if mark => {
                log_file::warn("missions", &format!("Interrupting Mission {mission} waits for OpenCode"));
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    /// Removes the Mission first: whatever fails next, no engine sends its agent anything anymore.
    async fn delete(&self, mission: Mission, sessions: bool) -> Reply {
        let (seen, id) = (self.seen, mission.id);
        let removed = self
            .with(move |store| {
                store.at_revision(&id, seen)?;
                store.remove(&id, now())
            })
            .await?;
        let endpoint = &self.opened.endpoint;
        for gone in &removed {
            let Some(session) = &gone.mission.session else { continue };
            let other = session.clone();
            let used =
                self.with(move |store| Ok((store.drives(&other)?.is_some(), store.coordinators()?.contains(&other))));
            let (shared, open) = used.await?;
            // Only a conversation created for the Mission goes with it.
            if sessions && gone.made && !shared && !self.asker.contains(session) {
                let _ = send(self.app, endpoint, Method::DELETE, &format!("/api/session/{session}")).await;
                continue;
            }
            if gone.at_work {
                let _ = interrupt(self.app, endpoint, session, self.asker).await;
            }
            if open {
                continue;
            }
            let _ = send(self.app, endpoint, Method::DELETE, &guide::path(session)).await;
        }
        Ok(json!({ "affectedIDs": removed.iter().map(|gone| &gone.mission.id).collect::<Vec<_>>() }))
    }
}

fn parse<T: serde::de::DeserializeOwned>(input: Value) -> Result<T, Error> {
    serde_json::from_value(input).map_err(|err| error(Status::BAD_REQUEST, &err.to_string()))
}

fn manual() -> Trigger {
    Trigger { kind: "manual".into(), cause: None }
}

fn check_conditions(rules: &[Rule]) -> Result<(), Error> {
    let mut conditions = rules.iter().flat_map(|rule| &rule.conditions);
    conditions.try_for_each(|condition| signals::check(condition).map_err(|why| error(Status::BAD_REQUEST, &why)))
}

fn refused(err: codenomad_missions::Error) -> Error {
    use codenomad_missions::Error as E;
    let message = err.to_string();
    let coded = |status, code: &str| (status, axum::Json(json!({ "error": message, "code": code })));
    match err {
        E::Stale => coded(Status::CONFLICT, "revision-conflict"),
        E::NotFound(_) => coded(Status::NOT_FOUND, "mission-not-found"),
        E::Conflict(_) => error(Status::CONFLICT, &message),
        E::Invalid(_) => error(Status::BAD_REQUEST, &message),
        E::Newer(_) | E::Sqlite(_) | E::Json(_) => error(Status::BAD_GATEWAY, &message),
    }
}

/// A Mission and its descendants.
fn tree<'a>(root: &str, documents: &'a [Value]) -> Vec<&'a Value> {
    let mut found: Vec<&Value> = documents.iter().filter(|mission| mission["id"] == root).collect();
    let mut next = 0;
    while let Some(parent) = found.get(next).map(|mission| &mission["id"]) {
        let children: Vec<_> = documents.iter().filter(|mission| mission["parentID"] == *parent).collect();
        found.extend(children);
        next += 1;
    }
    found
}

fn rollup(root: &Value, documents: &[Value]) -> Value {
    let tree = tree(root.as_str().unwrap_or_default(), documents);
    let missions = |status: &str| tree.iter().filter(|mission| mission["status"] == status).count();
    let tasks: Vec<&Value> = tree
        .iter()
        .flat_map(|mission| mission["nodes"].as_array().into_iter().flatten())
        .filter(|node| node["kind"] == "task" && node["retired"] != true)
        .collect();
    let steps = |status: &str| tasks.iter().filter(|node| node["status"] == status).count();
    let scheduled = tree
        .iter()
        .flat_map(|mission| mission["schedules"].as_array().into_iter().flatten())
        .filter(|schedule| schedule["enabled"] == true)
        .count();
    json!({
        "missionID": root,
        "totalMissions": tree.len(),
        "activeMissions": missions("running"),
        "idleMissions": missions("idle"),
        "pausedMissions": missions("paused"),
        "completedMissions": missions("completed"),
        "failedMissions": missions("failed"),
        "totalTasks": tasks.len(),
        "runningTasks": steps("running"),
        "blockedTasks": steps("blocked"),
        "completedTasks": steps("completed"),
        "failedTasks": steps("failed"),
        "scheduledCount": scheduled,
    })
}

/// What a page of the inventory shows: no body of a step, no report.
fn row(mut mission: Value) -> Value {
    let nodes = mission["nodes"].as_array().map(Vec::as_slice).unwrap_or_default();
    let active: Vec<&Value> = nodes.iter().filter(|node| node["retired"] != true).collect();
    let sessions: std::collections::HashSet<&str> =
        active.iter().copied().chain([&mission]).filter_map(|actor| actor["sessionID"].as_str()).collect();
    let (tasks, actors) = (active.len(), sessions.len());
    let scheduled = mission["schedules"].as_array().is_some_and(|schedules| !schedules.is_empty());
    if let Some(fields) = mission.as_object_mut() {
        for field in ["nodes", "reports", "autonomy"] {
            fields.remove(field);
        }
    }
    mission["taskCount"] = json!(tasks);
    mission["actorCount"] = json!(actors);
    mission["scheduled"] = json!(scheduled);
    mission
}
