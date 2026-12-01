use super::{
    super::{
        detail::Snapshot,
        directory::{Panel, SelectedTask, title},
        graph::classify_row_state,
        task_rows::{OpenTask, role_label, task_conversation_with_actors},
        view::{mission_status_and_tone, template_label},
    },
    BodyStatus, MAX_WHOLE_BODY_UNITS, ReaderTarget,
    compare_view::render_compare_artifact,
    coordinator_readout_report, current_task_report, overview_progress,
    playbook_view::render_playbook,
    sections::{
        body_status_note, json_list_section, local_section, local_section_body, remote_section,
    },
    task_history_reports,
};
use crate::{
    components::window_close_button,
    strings::{locale, t},
};
use codenomad_client::missions::{
    ActorState, BriefingDoc, BriefingItem, CompareArtifact, ContentSelector, FullTaskReport,
    Profiles, Report, ReportOutcome, Task, TaskStatus,
};
use rune::{El, Tx, col, text};
use rune_theme_codenomad::{
    Space, TextRole, catalogue,
    git_panel::{self as theme, ButtonLook::Flat},
    layout::{self, Layout, dark},
    missions::{self as mtheme, StatusTone},
};
use std::collections::HashSet;

type PanelOwner<S> = fn(&mut S) -> Option<&mut Panel>;

pub(super) struct Scoped<S> {
    owner: PanelOwner<S>,
    scope: std::rc::Rc<()>,
}

impl<S> Clone for Scoped<S> {
    fn clone(&self) -> Self {
        Self {
            owner: self.owner,
            scope: self.scope.clone(),
        }
    }
}

impl<S> Scoped<S> {
    pub(super) fn new(owner: PanelOwner<S>, scope: std::rc::Rc<()>) -> Self {
        Self { owner, scope }
    }

    pub(super) fn get<'a>(&self, state: &'a mut S) -> Option<&'a mut Panel> {
        (self.owner)(state).filter(|panel| std::rc::Rc::ptr_eq(&panel.scope, &self.scope))
    }
}

#[cfg(test)]
pub(crate) fn view<S: 'static>(
    panel: &Panel,
    owner: PanelOwner<S>,
    on_close: impl Fn(&mut S, &mut Tx) + Clone + 'static,
) -> El {
    view_with_open(panel, owner, None, on_close)
}

pub(crate) fn view_with_open<S: 'static>(
    panel: &Panel,
    owner: PanelOwner<S>,
    open_conversation: Option<OpenTask<S>>,
    on_close: impl Fn(&mut S, &mut Tx) + Clone + 'static,
) -> El {
    let Some(target) = panel.reader.target() else {
        return rune::el();
    };
    let scoped = Scoped::new(owner, panel.scope.clone());
    let snapshot = target.mission_id().and_then(|mid| {
        panel
            .detail
            .snapshot
            .as_ref()
            .filter(|s| s.header.root.id == mid)
    });
    let (heading, status, info_help, subtitle) = header_meta(panel, target, snapshot);
    let header_action = match (target, snapshot, open_conversation) {
        (
            ReaderTarget::Task {
                task_id, task_key, ..
            },
            Some(snap),
            Some(open),
        ) => snap
            .tasks
            .find_by_id_or_key(task_id, task_key)
            .and_then(|task| {
                let actors = panel.observation.current_actors();
                task_conversation_with_actors(
                    snap.header.root.coordinator_session_id(),
                    &actors,
                    task,
                )
            })
            .map(|session_id| {
                mtheme::reader_open_conversation_button(
                    t("missionsPanel.action.openConversation"),
                    move |s: &mut S, tx| {
                        open(s, session_id.clone(), tx);
                        tx.instant();
                    },
                )
                .key("mission-reader-open-conversation")
            }),
        _ => None,
    };
    let close_owner = scoped.clone();
    let close_btn = window_close_button::scoped_close_button(
        &panel.reader.close,
        "mission-reader-close",
        dark(),
        Some(t("missions.control.reader.close")),
        move |s: &mut S| close_owner.get(s).map(|p| &mut p.reader.close),
        move |s: &mut S, tx| on_close(s, tx),
    );
    let header = mtheme::reader_header(
        &heading,
        status.as_ref().map(|(label, tone)| (label.as_str(), *tone)),
        subtitle.as_deref(),
        header_action,
        close_btn,
    );

    let mut content = col().full_width().separate(Space::Lg);
    if let Some(tip) = info_help.as_deref() {
        content = content.child(mtheme::reader_info_row(tip));
    }
    if let ReaderTarget::Playbook {
        template,
        task_mode,
    } = target
    {
        content = content.child(render_playbook(panel, &scoped, *template, *task_mode));
    } else if let Some(snapshot) = snapshot {
        let project_id = snapshot.header.root.project_id();
        match target {
            ReaderTarget::Overview { mission_id } => {
                content = overview_body(content, panel, snapshot, project_id, mission_id, &scoped);
            }
            ReaderTarget::Task {
                mission_id,
                task_id,
                task_key,
            } => {
                if let Some(task) = snapshot.tasks.find_by_id_or_key(task_id, task_key) {
                    content = task_body(
                        content, panel, snapshot, project_id, mission_id, task, &scoped,
                    );
                } else if panel.reader.lookup_failed().is_some() {
                    let retry_owner = scoped.clone();
                    content = content
                        .child(theme::note(t("missionsPanel.pages.failed"), "alert"))
                        .child(
                            layout::action_row().child(
                                theme::button(
                                    t("missionsPanel.reader.retry"),
                                    Flat,
                                    false,
                                    move |s: &mut S, tx| {
                                        if let Some(p) = retry_owner.get(s) {
                                            p.reader.clear_lookup_error();
                                            p.wake();
                                            tx.instant();
                                        }
                                    },
                                )
                                .key("mission-reader-detail-retry"),
                            ),
                        );
                } else if panel.detail.busy()
                    || (!panel.detail.failed
                        && snapshot.tasks.len() < snapshot.header.tasks.page.total
                        && !panel.detail.lookup_settled(task_id, task_key))
                {
                    content = content.child(theme::note(t("missions.control.loading"), "status"));
                } else if panel.detail.failed {
                    let retry_owner = scoped.clone();
                    content = content
                        .child(theme::note(t("missionsPanel.pages.failed"), "alert"))
                        .child(
                            layout::action_row().child(
                                theme::button(
                                    t("missionsPanel.reader.retry"),
                                    Flat,
                                    false,
                                    move |s: &mut S, tx| {
                                        if let Some(p) = retry_owner.get(s) {
                                            p.detail.retry();
                                            p.wake();
                                            tx.instant();
                                        }
                                    },
                                )
                                .key("mission-reader-detail-retry"),
                            ),
                        );
                } else {
                    content =
                        content.child(theme::note(t("missions.control.reader.missing"), "status"));
                }
            }
            ReaderTarget::Playbook { .. } => {}
        }
        let target_missing_lookup_failed = matches!(
            target,
            ReaderTarget::Task { task_id, task_key, .. }
            if snapshot.tasks.find_by_id_or_key(task_id, task_key).is_none()
        ) && panel.reader.lookup_failed().is_some();
        if panel.reader.pending_lookup().is_some() {
            content = content.child(theme::note(t("missions.control.loading"), "status"));
        } else if panel.reader.lookup_failed().is_some() && !target_missing_lookup_failed {
            content = content.child(theme::note(t("missionsPanel.pages.failed"), "alert"));
        } else if panel.reader.lookup_missing().is_some() {
            content = content.child(theme::note(t("missions.control.reader.missing"), "status"));
        }
    } else if panel.detail.failed {
        let retry_owner = scoped.clone();
        content = content
            .child(theme::note(t("missionsPanel.pages.failed"), "alert"))
            .child(
                layout::action_row().child(
                    theme::button(
                        t("missionsPanel.reader.retry"),
                        Flat,
                        false,
                        move |s: &mut S, tx| {
                            if let Some(p) = retry_owner.get(s) {
                                p.detail.retry();
                                p.wake();
                                tx.instant();
                            }
                        },
                    )
                    .key("mission-reader-detail-retry"),
                ),
            );
    } else {
        content = content.child(theme::note(t("missions.control.loading"), "status"));
    }

    col()
        .full_width()
        .full_height()
        .reading_surface()
        .key("mission-reader")
        .role("region")
        .label(heading)
        .child(header)
        .child(
            theme::scroll()
                .remaining()
                .child(mtheme::reader_column(content)),
        )
}

fn header_meta(
    panel: &Panel,
    target: &ReaderTarget,
    snapshot: Option<&Snapshot>,
) -> (
    String,
    Option<(String, StatusTone)>,
    Option<String>,
    Option<String>,
) {
    match target {
        ReaderTarget::Overview { mission_id } => {
            if let Some(snap) = snapshot {
                let root = &snap.header.root;
                let has_summary = root.body("summary").is_some_and(|b| b.characters > 0);
                let has_briefing =
                    !has_summary && root.body("briefing").is_some_and(|b| b.characters > 0);
                let heading = t(if has_briefing {
                    "missions.briefing.title"
                } else {
                    "missions.control.overview"
                })
                .to_owned();
                let name = root.title.as_deref().filter(|s| !s.is_empty()).or_else(|| {
                    panel
                        .summaries
                        .iter()
                        .find(|row| row.id == root.id)
                        .map(title)
                });
                let (state_text, _) =
                    mission_status_and_tone(panel, &root.id, root.status, root.run_state);
                let info = name.map(|mission_name| format!("{mission_name} · {state_text}"));
                (heading, None, info, None)
            } else {
                let info = panel
                    .summaries
                    .iter()
                    .find(|row| row.id == *mission_id)
                    .map(|row| title(row).to_owned());
                (t("missions.control.overview").to_owned(), None, info, None)
            }
        }
        ReaderTarget::Task {
            task_id, task_key, ..
        } => {
            if let Some(snap) = snapshot
                && let Some(task) = snap.tasks.find_by_id_or_key(task_id, task_key)
            {
                let heading = if task.title.is_empty() {
                    task.key.clone()
                } else {
                    task.title.clone()
                };
                let coordinator = snap.header.root.coordinator_session_id();
                let actors = panel.observation.actor_states();
                let meta = classify_row_state(task, coordinator, Some(&actors), false).meta();
                let role = role_label(task.role());
                let info = if role.is_empty() {
                    format!("{} · {}", task.key, meta.label)
                } else {
                    format!("{} · {role} · {}", task.key, meta.label)
                };
                // BA92: matches Solid `MissionReader` — title only in header (no status pill,
                // no `key · role` subtitle); metadata sits behind the body's `i` info icon.
                (heading, None, Some(info), None)
            } else {
                (task_key.clone(), None, None, None)
            }
        }
        ReaderTarget::Playbook {
            template,
            task_mode,
        } => {
            let name = template_label(*template);
            let title_text =
                catalogue::format(locale(), "missions.playbook.title", &[("name", name)]);
            let mode_label = t(match task_mode {
                codenomad_client::missions::TaskMode::Native => "missions.taskMode.native",
                codenomad_client::missions::TaskMode::Independent => {
                    "missions.taskMode.independent"
                }
            });
            (
                title_text,
                Some((mode_label.to_owned(), StatusTone::Neutral)),
                None,
                None,
            )
        }
    }
}

fn overview_body<S: 'static>(
    mut body: El,
    panel: &Panel,
    snapshot: &Snapshot,
    project_id: &str,
    mission_id: &str,
    scoped: &Scoped<S>,
) -> El {
    let root = &snapshot.header.root;
    let has_summary = root.body("summary").is_some_and(|b| b.characters > 0);
    let has_briefing = !has_summary && root.body("briefing").is_some_and(|b| b.characters > 0);

    if has_briefing {
        let selector = ContentSelector::mission("briefing");
        let view = panel.reader.body_view(project_id, mission_id, &selector);
        let key = (project_id.to_owned(), mission_id.to_owned(), selector);
        if let Some(loaded) = view.body
            && loaded.utf16_len >= loaded.characters
            && let Ok(doc) = serde_json::from_str::<BriefingDoc>(&loaded.text)
        {
            let stale = (root.revision > doc.based_on_revision.saturating_add(1))
                .then(|| t("missions.briefing.changed"));
            let mut groups = Vec::new();
            if !doc.summary.is_empty() {
                groups.push(local_section(
                    panel,
                    scoped,
                    "briefing-summary",
                    "missions.control.summary",
                    &doc.summary,
                    false,
                    true,
                ));
            }
            for (name, label, glyph, tone, items) in [
                (
                    "achieved",
                    "missions.briefing.achieved",
                    &mtheme::CHECK_CIRCLE,
                    StatusTone::Completed,
                    &doc.achieved,
                ),
                (
                    "ongoing",
                    "missions.briefing.ongoing",
                    &mtheme::PLAY,
                    StatusTone::Running,
                    &doc.ongoing,
                ),
                (
                    "obstacles",
                    "missions.briefing.obstacles",
                    &mtheme::ALERT_CIRCLE,
                    StatusTone::Blocked,
                    &doc.obstacles,
                ),
                (
                    "next",
                    "missions.briefing.next",
                    &mtheme::CIRCLE_DOT,
                    StatusTone::Prepared,
                    &doc.next,
                ),
            ] {
                if let Some(el) = briefing_section(panel, snapshot, mission_id, scoped, name, items)
                {
                    groups.push(mtheme::briefing_group(t(label), glyph, tone, el));
                }
            }
            if view.status == BodyStatus::Error {
                groups.push(body_status_note(BodyStatus::Error, key, "briefing", scoped));
            }
            body = body.child(mtheme::briefing_card(
                t("missions.briefing.title"),
                stale,
                groups,
            ));
        } else {
            body = body.child(body_status_note(view.status, key, "briefing", scoped));
        }
    } else if has_summary {
        body = body.child(remote_section(
            panel,
            scoped,
            "summary",
            "missions.control.summary",
            project_id,
            mission_id,
            ContentSelector::mission("summary"),
            false,
        ));
    } else {
        let (recorded, blockers) = overview_progress(snapshot);
        if !recorded.is_empty() {
            body = body.child(progress_section(
                panel,
                snapshot,
                project_id,
                mission_id,
                scoped,
                "recorded",
                "missions.tracking.recorded",
                &recorded,
            ));
        }
        if !blockers.is_empty() {
            body = body.child(progress_section(
                panel,
                snapshot,
                project_id,
                mission_id,
                scoped,
                "obstacles",
                "missions.tracking.obstacles",
                &blockers,
            ));
        }
    }

    if root.body("objective").is_some() {
        body = body.child(remote_section(
            panel,
            scoped,
            "objective",
            "missions.control.objective",
            project_id,
            mission_id,
            ContentSelector::mission("objective"),
            false,
        ));
    } else if !root.excerpt.is_empty() {
        body = body.child(local_section(
            panel,
            scoped,
            "objective",
            "missions.control.objective",
            &root.excerpt,
            false,
            true,
        ));
    }

    if root.body("notes").is_some_and(|b| b.characters > 0) {
        body = body.child(remote_section(
            panel,
            scoped,
            "notes",
            "missions.control.notes",
            project_id,
            mission_id,
            ContentSelector::mission("notes"),
            false,
        ));
    }
    body
}

#[allow(clippy::too_many_arguments)]
fn progress_section<S: 'static>(
    panel: &Panel,
    snapshot: &Snapshot,
    project_id: &str,
    mission_id: &str,
    scoped: &Scoped<S>,
    name: &str,
    label_key: &str,
    entries: &[(&Task, &Report)],
) -> El {
    let mut parts = Vec::new();
    let mut task_keys = Vec::new();
    let mut all_complete = true;
    let mut errors = Vec::new();
    for (task, report) in entries {
        let title = if task.title.is_empty() {
            task.key.as_str()
        } else {
            task.title.as_str()
        };
        let selector = ContentSelector::report(report.id.clone(), "summary");
        let view = panel.reader.body_view(project_id, mission_id, &selector);
        let complete = view
            .body
            .filter(|b| b.utf16_len >= b.characters)
            .map(|b| b.text.as_str());
        if report.body("summary").is_some_and(|b| b.characters > 0) && complete.is_none() {
            all_complete = false;
        }
        if view.status == BodyStatus::Error {
            errors.push((
                (project_id.to_owned(), mission_id.to_owned(), selector),
                format!("progress-{name}-{}", report.id),
            ));
        }
        let summary = complete.or_else(|| report.excerpt()).unwrap_or_default();
        parts.push(if summary.is_empty() {
            title.to_owned()
        } else {
            format!("{title}\n\n{summary}")
        });
        task_keys.push(task.key.as_str());
    }
    let joined = parts.join("\n\n");
    let mut section = local_section(
        panel,
        scoped,
        &format!("progress-{name}"),
        label_key,
        &joined,
        false,
        all_complete,
    );
    for (key, sec_id) in errors {
        section = section.child(body_status_note(BodyStatus::Error, key, &sec_id, scoped));
    }
    if let Some(links) = task_links_row(
        snapshot,
        mission_id,
        scoped,
        &format!("progress-{name}"),
        &task_keys,
    ) {
        section = section.child(links);
    }
    section
}

fn briefing_section<S: 'static>(
    panel: &Panel,
    snapshot: &Snapshot,
    mission_id: &str,
    scoped: &Scoped<S>,
    name: &str,
    items: &[BriefingItem],
) -> Option<El> {
    let lines: Vec<&str> = items
        .iter()
        .map(|item| item.text.as_str())
        .filter(|text| !text.is_empty())
        .collect();
    if lines.is_empty() {
        return None;
    }
    let joined = lines.join("\n\n");
    let mut section = local_section_body(
        panel,
        scoped,
        &format!("briefing-{name}"),
        &joined,
        false,
        true,
    );
    let keys: Vec<&str> = items
        .iter()
        .flat_map(|item| item.task_keys.iter().map(String::as_str))
        .collect();
    if let Some(links) = task_links_row(
        snapshot,
        mission_id,
        scoped,
        &format!("briefing-{name}"),
        &keys,
    ) {
        section = section.child(links);
    }
    Some(section)
}

fn task_links_row<S: 'static>(
    snapshot: &Snapshot,
    mission_id: &str,
    scoped: &Scoped<S>,
    prefix: &str,
    keys: &[&str],
) -> Option<El> {
    let has_offpage = snapshot.tasks.len() < snapshot.header.tasks.page.total;
    let mut seen = HashSet::new();
    let mut buttons = Vec::new();
    for &key in keys {
        if !seen.insert(key) {
            continue;
        }
        let target = snapshot.tasks.find_by_key(key);
        if target.is_none() && !has_offpage {
            continue;
        }
        let label = target
            .map(|task| {
                if task.title.is_empty() {
                    task.key.as_str()
                } else {
                    task.title.as_str()
                }
            })
            .unwrap_or(key);
        let mid = mission_id.to_owned();
        let tid = target.map(|t| t.id.clone());
        let tkey = key.to_owned();
        let owner = scoped.clone();
        buttons.push(
            layout::button_tx(label, false, move |s: &mut S, tx: &mut Tx| {
                if let Some(p) = owner.get(s) {
                    if let Some(tid) = &tid {
                        p.selected_task = Some(SelectedTask {
                            mission_id: mid.clone(),
                            task_id: tid.clone(),
                            task_key: tkey.clone(),
                        });
                        p.detail.cancel_lookup();
                        p.acknowledge_task(&mid, tid, &tkey);
                        p.reader.open_task(mid.clone(), tid.clone(), tkey.clone());
                        tx.focus("mission-reader-close", tx.focus_visible());
                    } else {
                        p.reader.request_task_lookup(mid.clone(), tkey.clone());
                    }
                    p.wake();
                }
            })
            .key(format!("mission-reader-{prefix}-{key}")),
        );
    }
    if buttons.is_empty() {
        return None;
    }
    let mut row = layout::action_row();
    for btn in buttons {
        row = row.child(btn);
    }
    Some(row)
}

fn task_status_label_key(task: &Task) -> &'static str {
    if task.replaced_by_task_key().is_some() || task.status == TaskStatus::Withdrawn {
        return "missions.control.task.status.superseded";
    }
    match task.status {
        TaskStatus::Blocked => "missions.control.task.status.blocked",
        TaskStatus::Ready => "missions.control.task.status.ready",
        TaskStatus::Dispatching => "missions.control.task.status.dispatching",
        TaskStatus::Queued => "missions.control.task.status.queued",
        TaskStatus::Completed => "missions.control.task.status.completed",
        TaskStatus::NeedsInput => "missions.progress.obstacle",
        TaskStatus::Failed => "missions.control.task.status.failed",
        TaskStatus::Withdrawn => "missions.control.task.status.superseded",
    }
}

fn actor_activity_label_key(state: Option<ActorState>) -> &'static str {
    match state {
        Some(ActorState::Running) => "missions.control.activity.state.running",
        Some(ActorState::Queued) => "missions.control.activity.state.queued",
        Some(ActorState::Background) => "missions.control.activity.state.background",
        Some(ActorState::Permission) => "missions.control.activity.state.permission",
        Some(ActorState::Form) => "missions.control.activity.state.form",
        Some(ActorState::IdleWithoutReport) => {
            "missions.control.activity.state.idle-without-report"
        }
        Some(ActorState::Missing) => "missions.control.activity.state.missing",
        Some(ActorState::Unknown) | None => "missions.control.activity.state.unknown",
    }
}

#[allow(clippy::too_many_arguments)]
fn task_body<S: 'static>(
    mut body: El,
    panel: &Panel,
    snapshot: &Snapshot,
    project_id: &str,
    mission_id: &str,
    task: &Task,
    scoped: &Scoped<S>,
) -> El {
    let profiles = snapshot.header.root.profiles();
    let current = current_task_report(snapshot, task);
    let current_id = current.map(|r| r.id.as_str());

    // 1. Outcome / status in plain text + Summary / Next / Evidence prose (`mission-task-reader.tsx:65-80`).
    if let Some(report) = current {
        body = render_report(
            body,
            panel,
            scoped,
            project_id,
            mission_id,
            report,
            profiles.as_ref(),
            task.role() == "comparator",
            false,
            "report",
            "report-artifact",
        );
    } else if task.status == TaskStatus::Completed {
        body = body.child(mtheme::reader_status_line(t("missionsPanel.task.done")));
        if let Some(readout) = coordinator_readout_report(snapshot, task) {
            if readout.body("summary").is_some_and(|b| b.characters > 0) {
                body = body.child(remote_section(
                    panel,
                    scoped,
                    "readout-summary",
                    "missionsPanel.task.readout",
                    project_id,
                    mission_id,
                    ContentSelector::report(readout.id.clone(), "summary"),
                    false,
                ));
            } else if let Some(excerpt) = readout.excerpt()
                && !excerpt.is_empty()
            {
                body = body.child(local_section(
                    panel,
                    scoped,
                    "readout-summary",
                    "missionsPanel.task.readout",
                    excerpt,
                    false,
                    true,
                ));
            }
        }
    } else {
        if matches!(task.status, TaskStatus::Blocked | TaskStatus::NeedsInput) {
            body = body.child(mtheme::reader_status_line(t(task_status_label_key(task))));
        }
        body = body.child(mtheme::reader_status_line(t(
            "missions.progress.noTaskResult",
        )));
    }

    // 2. Dependencies (`blockedBy`, `unblocks`, `replacedBy`, omitted dependents — `mission-task-reader.tsx:81-87`).
    let has_offpage = snapshot.tasks.len() < snapshot.header.tasks.page.total;
    let unblocks: Vec<&Task> = if task.status == TaskStatus::Completed {
        Vec::new()
    } else {
        snapshot
            .tasks
            .iter()
            .filter(|other| {
                other.blocked_by.iter().any(|k| k == &task.key)
                    && other.status != TaskStatus::Withdrawn
                    && other.replaced_by_task_key().is_none()
            })
            .collect()
    };
    let loaded_dependents = snapshot
        .tasks
        .iter()
        .filter(|other| other.blocked_by.iter().any(|k| k == &task.key))
        .count() as u64;
    let omitted_dependents = if has_offpage && task.status != TaskStatus::Completed {
        task.dependents().saturating_sub(loaded_dependents)
    } else {
        0
    };
    let replaced_by = task.replaced_by_task_key();
    if !task.blocked_by.is_empty()
        || !unblocks.is_empty()
        || replaced_by.is_some()
        || omitted_dependents > 0
    {
        let mut deps = col().full_width().separate(Space::Xxs);
        for dep_key in &task.blocked_by {
            let target = snapshot.tasks.find_by_key(dep_key);
            let name = target
                .map(|t| {
                    if t.title.is_empty() {
                        t.key.as_str()
                    } else {
                        t.title.as_str()
                    }
                })
                .unwrap_or(dep_key.as_str());
            let label = catalogue::format(
                locale(),
                "missions.control.task.blockedBy",
                &[("tasks", name)],
            );
            let owner = scoped.clone();
            let mid = mission_id.to_owned();
            let tid = target.map(|t| t.id.clone());
            let tkey = dep_key.clone();
            let disabled = target.is_none() && !has_offpage;
            deps = deps.child(
                mtheme::reader_task_link(&label, disabled, move |s: &mut S, tx: &mut Tx| {
                    if let Some(p) = owner.get(s) {
                        if let Some(tid) = &tid {
                            p.selected_task = Some(SelectedTask {
                                mission_id: mid.clone(),
                                task_id: tid.clone(),
                                task_key: tkey.clone(),
                            });
                            p.detail.cancel_lookup();
                            p.acknowledge_task(&mid, tid, &tkey);
                            p.reader.open_task(mid.clone(), tid.clone(), tkey.clone());
                            tx.focus("mission-reader-close", tx.focus_visible());
                        } else {
                            p.reader.request_task_lookup(mid.clone(), tkey.clone());
                        }
                        p.wake();
                    }
                })
                .key(format!("mission-reader-dep-{dep_key}")),
            );
        }
        for other in &unblocks {
            let name = if other.title.is_empty() {
                other.key.as_str()
            } else {
                other.title.as_str()
            };
            let label = catalogue::format(
                locale(),
                "missionsPanel.task.unblocks",
                &[("tasks", name), ("task", name)],
            );
            let owner = scoped.clone();
            let mid = mission_id.to_owned();
            let tid = other.id.clone();
            let tkey = other.key.clone();
            deps = deps.child(
                mtheme::reader_task_link(&label, false, move |s: &mut S, tx: &mut Tx| {
                    if let Some(p) = owner.get(s) {
                        p.selected_task = Some(SelectedTask {
                            mission_id: mid.clone(),
                            task_id: tid.clone(),
                            task_key: tkey.clone(),
                        });
                        p.detail.cancel_lookup();
                        p.acknowledge_task(&mid, &tid, &tkey);
                        p.reader.open_task(mid.clone(), tid.clone(), tkey.clone());
                        tx.focus("mission-reader-close", tx.focus_visible());
                        p.wake();
                    }
                })
                .key(format!("mission-reader-unblocks-{}", other.key)),
            );
        }
        if let Some(next_key) = replaced_by {
            let target = snapshot.tasks.find_by_key(next_key);
            let name = target
                .map(|t| {
                    if t.title.is_empty() {
                        t.key.as_str()
                    } else {
                        t.title.as_str()
                    }
                })
                .unwrap_or(next_key);
            let label = catalogue::format(
                locale(),
                "missions.control.task.replacedBy",
                &[("task", name), ("tasks", name)],
            );
            let owner = scoped.clone();
            let mid = mission_id.to_owned();
            let tid = target.map(|t| t.id.clone());
            let tkey = next_key.to_owned();
            let disabled = target.is_none() && !has_offpage;
            deps = deps.child(
                mtheme::reader_task_link(&label, disabled, move |s: &mut S, tx: &mut Tx| {
                    if let Some(p) = owner.get(s) {
                        if let Some(tid) = &tid {
                            p.selected_task = Some(SelectedTask {
                                mission_id: mid.clone(),
                                task_id: tid.clone(),
                                task_key: tkey.clone(),
                            });
                            p.detail.cancel_lookup();
                            p.acknowledge_task(&mid, tid, &tkey);
                            p.reader.open_task(mid.clone(), tid.clone(), tkey.clone());
                            tx.focus("mission-reader-close", tx.focus_visible());
                        } else {
                            p.reader.request_task_lookup(mid.clone(), tkey.clone());
                        }
                        p.wake();
                    }
                })
                .key(format!("mission-reader-replaced-{next_key}")),
            );
        }
        if omitted_dependents > 0 {
            let count_str = omitted_dependents.to_string();
            let note = catalogue::format(
                locale(),
                if omitted_dependents == 1 {
                    "missionsPanel.task.omittedDependents.one"
                } else {
                    "missionsPanel.task.omittedDependents.other"
                },
                &[("count", &count_str)],
            );
            deps = deps.child(text(&note).text_role(TextRole::Small).wrap_anywhere());
        }
        body = body.child(deps);
    }

    // 3. Previous and late results (`mission-task-reader.tsx:88-119`).
    let compact_history = task_history_reports(snapshot, task);
    let loaded_total = compact_history.len() as u64 + u64::from(current.is_some());
    let omitted_history = task.report_count.saturating_sub(loaded_total);
    let all_history_open = panel.reader.is_disclosure_open("task-all-history");
    let full_history_selector = ContentSelector::task(task.key.clone(), "reports");
    let history_unavailable = task
        .body("reports")
        .is_none_or(|b| b.characters > MAX_WHOLE_BODY_UNITS);
    let full_history_view = (all_history_open && !history_unavailable).then(|| {
        panel
            .reader
            .body_view(project_id, mission_id, &full_history_selector)
    });
    let full_history_complete =
        full_history_view.and_then(|v| v.body.filter(|b| b.utf16_len >= b.characters));
    let full_history: Option<Vec<FullTaskReport>> = full_history_complete
        .and_then(|loaded| serde_json::from_str::<Vec<FullTaskReport>>(&loaded.text).ok())
        .filter(|list| {
            let mut ids = HashSet::with_capacity(list.len());
            list.iter()
                .all(|r| r.task_key == task.key && ids.insert(r.id.as_str()))
        })
        .map(|mut list| {
            list.retain(|r| Some(r.id.as_str()) != current_id);
            list.sort_unstable_by(|a, b| {
                b.created_at
                    .cmp(&a.created_at)
                    .then_with(|| a.id.cmp(&b.id))
            });
            list
        });

    if !compact_history.is_empty() || omitted_history > 0 {
        body = body.child(mtheme::reader_section_heading(t(
            "missions.progress.previousResults",
        )));
        if !all_history_open && omitted_history > 0 {
            let toggle_owner = scoped.clone();
            body = body.child(
                mtheme::reader_task_link(
                    t("missionsPanel.task.showAllHistory"),
                    false,
                    move |s: &mut S, tx: &mut Tx| {
                        if let Some(p) = toggle_owner.get(s) {
                            p.reader.toggle_disclosure("task-all-history");
                            p.wake();
                            tx.instant();
                        }
                    },
                )
                .key("mission-reader-show-all-history"),
            );
        }
        if all_history_open && history_unavailable {
            body = body.child(theme::note(
                t("missions.control.reader.unavailable"),
                "alert",
            ));
        } else if let Some(view) = full_history_view
            && (full_history.is_none() || view.status == BodyStatus::Error)
        {
            let status = if view.status == BodyStatus::Error
                || (full_history_complete.is_some() && full_history.is_none())
            {
                BodyStatus::Error
            } else {
                view.status
            };
            let key = (
                project_id.to_owned(),
                mission_id.to_owned(),
                full_history_selector,
            );
            body = body.child(body_status_note(status, key, "task-all-history", scoped));
        }
        if let Some(full_list) = &full_history {
            for report in full_list {
                body = render_full_history_item(body, panel, scoped, report, profiles.as_ref());
            }
        } else {
            for report in compact_history {
                let disc_id = format!("history-report-{}", report.id);
                let open = panel.reader.is_disclosure_open(&disc_id);
                let kind_label = t(if report.is_late() {
                    "missions.control.report.late"
                } else {
                    "missions.progress.previousAttempt"
                });
                let label = match report.excerpt().filter(|s| !s.is_empty()) {
                    Some(excerpt) => format!("{kind_label} · {excerpt}"),
                    None => kind_label.to_owned(),
                };
                let toggle_owner = scoped.clone();
                let toggle_id = disc_id.clone();
                let mut block = col().full_width().separate(Space::Xs).child(
                    mtheme::reader_disclosure_trigger(&label, open, move |s: &mut S, tx| {
                        if let Some(p) = toggle_owner.get(s) {
                            p.reader.toggle_disclosure(&toggle_id);
                            p.wake();
                            tx.instant();
                        }
                    })
                    .key(format!("mission-reader-toggle-{disc_id}")),
                );
                if open {
                    block = render_report(
                        block,
                        panel,
                        scoped,
                        project_id,
                        mission_id,
                        report,
                        profiles.as_ref(),
                        false,
                        true,
                        &format!("history-{}", report.id),
                        &format!("report-artifact-{}", report.id),
                    );
                }
                body = body.child(block);
            }
        }
    }

    // 4. Collapsible disclosure 1: `▸ Brief de tâche` (`mission-task-reader.tsx:120-124`).
    if task.body("brief").is_some() {
        let open = panel.reader.is_disclosure_open("task-brief");
        let toggle_owner = scoped.clone();
        let mut block = col().full_width().separate(Space::Xs).child(
            mtheme::reader_disclosure_trigger(
                t("missions.control.brief"),
                open,
                move |s: &mut S, tx| {
                    if let Some(p) = toggle_owner.get(s) {
                        p.reader.toggle_disclosure("task-brief");
                        p.wake();
                        tx.instant();
                    }
                },
            )
            .key("mission-reader-toggle-task-brief"),
        );
        if open {
            block = block.child(remote_section(
                panel,
                scoped,
                "brief",
                "missions.control.brief",
                project_id,
                mission_id,
                ContentSelector::task(task.key.clone(), "brief"),
                false,
            ));
        }
        body = body.child(block);
    }

    // 5. Collapsible disclosure 2: `▸ Détails techniques` (`mission-task-reader.tsx:125-155`).
    let tech_open = panel.reader.is_disclosure_open("task-technical");
    let tech_owner = scoped.clone();
    let mut tech_block = col().full_width().separate(Space::Sm).child(
        mtheme::reader_disclosure_trigger(
            t("missions.control.task.details"),
            tech_open,
            move |s: &mut S, tx| {
                if let Some(p) = tech_owner.get(s) {
                    p.reader.toggle_disclosure("task-technical");
                    p.wake();
                    tx.instant();
                }
            },
        )
        .key("mission-reader-toggle-task-technical"),
    );
    if tech_open {
        let role = role_label(task.role());
        let status_text = t(task_status_label_key(task));
        tech_block = tech_block
            .child(mtheme::reader_section_heading(t(
                "missions.control.task.details",
            )))
            .child(mtheme::reader_technical_meta(&task.key, &role, status_text));
        let mut predecessors: Vec<String> = Vec::new();
        if let Some(prev) = task.replaces_task_key() {
            predecessors.push(prev.to_owned());
        }
        for other in snapshot.tasks.iter() {
            if other.replaced_by_task_key() == Some(task.key.as_str())
                && !predecessors.iter().any(|k| k == &other.key)
            {
                predecessors.push(other.key.clone());
            }
        }
        if !predecessors.is_empty() {
            let mut pred_col =
                col()
                    .full_width()
                    .separate(Space::Xs)
                    .child(mtheme::reader_section_heading(t(
                        "missions.control.history.before",
                    )));
            for pred_key in predecessors {
                let target = snapshot.tasks.find_by_key(&pred_key);
                let title = target
                    .map(|other| other.title.as_str())
                    .unwrap_or(&pred_key);
                let tid = target.map(|other| other.id.clone());
                let disabled = target.is_none() && !has_offpage;
                let owner = scoped.clone();
                let mid = mission_id.to_owned();
                let tkey = pred_key.clone();
                pred_col = pred_col.child(
                    mtheme::reader_task_link(title, disabled, move |s: &mut S, tx: &mut Tx| {
                        if let Some(p) = owner.get(s) {
                            if let Some(tid) = &tid {
                                p.selected_task = Some(SelectedTask {
                                    mission_id: mid.clone(),
                                    task_id: tid.clone(),
                                    task_key: tkey.clone(),
                                });
                                p.detail.cancel_lookup();
                                p.acknowledge_task(&mid, tid, &tkey);
                                p.reader.open_task(mid.clone(), tid.clone(), tkey.clone());
                                tx.focus("mission-reader-close", tx.focus_visible());
                            } else {
                                p.reader.request_task_lookup(mid.clone(), tkey.clone());
                            }
                            p.wake();
                        }
                    })
                    .key(format!("mission-reader-predecessor-{pred_key}")),
                );
            }
            tech_block = tech_block.child(pred_col);
        }
        if task.status == TaskStatus::Withdrawn && task.outstanding_execution() {
            tech_block = tech_block.child(
                text(t("missions.control.task.retiredRunning"))
                    .role("status")
                    .text_role(TextRole::Small)
                    .wrap_anywhere(),
            );
        }
        let mut exec_facts: Vec<(&str, String)> = Vec::new();
        if let Some(generation) = task.contract_generation() {
            exec_facts.push((
                t("missions.control.native.generation"),
                generation.to_string(),
            ));
        }
        let actor_state = task
            .actor_session_id()
            .and_then(|sid| panel.observation.actor_states().get(sid).copied());
        exec_facts.push((
            t("missions.control.activity.title"),
            t(actor_activity_label_key(actor_state)).to_owned(),
        ));
        let fact_refs: Vec<(&str, &str)> =
            exec_facts.iter().map(|(k, v)| (*k, v.as_str())).collect();
        tech_block = tech_block
            .child(mtheme::reader_section_heading(t(
                "missions.control.execution.title",
            )))
            .child(mtheme::schedule_facts(&fact_refs));

        if let Some(report) = current {
            let outcome = t(match report.outcome {
                ReportOutcome::Completed => "missions.control.report.outcome.completed",
                ReportOutcome::Blocked => "missions.control.report.outcome.blocked",
                ReportOutcome::Failed => "missions.control.report.outcome.failed",
            });
            tech_block = tech_block
                .child(mtheme::reader_section_heading(t(
                    "missions.control.native.business",
                )))
                .child(text(outcome).text_role(TextRole::Small).wrap_anywhere());
            if report.is_late() {
                tech_block = tech_block.child(
                    text(t("missions.control.report.late"))
                        .text_role(TextRole::Small)
                        .wrap_anywhere(),
                );
            }
            if report.body("artifact").is_some_and(|b| b.characters > 0) {
                tech_block = tech_block.child(remote_section(
                    panel,
                    scoped,
                    "report-artifact",
                    "missions.control.artifact",
                    project_id,
                    mission_id,
                    ContentSelector::report(report.id.clone(), "artifact"),
                    true,
                ));
            }
        }
    }
    body = body.child(tech_block);
    body
}

fn render_full_history_item<S: 'static>(
    body: El,
    panel: &Panel,
    scoped: &Scoped<S>,
    report: &FullTaskReport,
    profiles: Option<&Profiles>,
) -> El {
    let disc_id = format!("history-report-{}", report.id);
    let open = panel.reader.is_disclosure_open(&disc_id);
    let kind_label = t(if report.late {
        "missions.control.report.late"
    } else {
        "missions.progress.previousAttempt"
    });
    let label = if report.summary.is_empty() {
        kind_label.to_owned()
    } else {
        let first_line = report.summary.lines().next().unwrap_or_default().trim();
        format!("{kind_label} · {first_line}")
    };
    let toggle_owner = scoped.clone();
    let toggle_id = disc_id.clone();
    let mut block = col().full_width().separate(Space::Xs).child(
        mtheme::reader_disclosure_trigger(&label, open, move |s: &mut S, tx| {
            if let Some(p) = toggle_owner.get(s) {
                p.reader.toggle_disclosure(&toggle_id);
                p.wake();
                tx.instant();
            }
        })
        .key(format!("mission-reader-toggle-{disc_id}")),
    );
    if open {
        let outcome = t(match report.outcome {
            ReportOutcome::Completed => "missions.control.report.outcome.completed",
            ReportOutcome::Blocked => "missions.control.report.outcome.blocked",
            ReportOutcome::Failed => "missions.control.report.outcome.failed",
        });
        block = block.child(text(outcome).text_role(TextRole::Small));
        if report.late {
            block = block.child(text(t("missions.control.report.late")).text_role(TextRole::Small));
        }
        if !report.summary.is_empty() {
            block = block.child(local_section(
                panel,
                scoped,
                &format!("history-{}-summary", report.id),
                "missions.control.summary",
                &report.summary,
                false,
                true,
            ));
        }
        if !report.next.is_empty() {
            let joined = report.next.join("\n\n");
            block = block.child(local_section(
                panel,
                scoped,
                &format!("history-{}-next", report.id),
                "missions.control.report.next",
                &joined,
                false,
                true,
            ));
        }
        if !report.evidence.is_empty() {
            let joined = report.evidence.join("\n\n");
            block = block.child(local_section(
                panel,
                scoped,
                &format!("history-{}-evidence", report.id),
                "missions.control.report.evidence",
                &joined,
                false,
                true,
            ));
        }
        if let Some(artifact) = &report.artifact {
            if let Some(compare) = CompareArtifact::parse(artifact) {
                block = block.child(render_compare_artifact(
                    panel, scoped, &report.id, &compare, profiles,
                ));
            } else if let Ok(pretty) = serde_json::to_string_pretty(artifact) {
                let art_disc = format!("report-artifact-{}", report.id);
                let art_open = panel.reader.is_disclosure_open(&art_disc);
                let art_owner = scoped.clone();
                let art_key = art_disc.clone();
                let mut art_block = col().full_width().separate(Space::Xs).child(
                    layout::button(t("missions.control.artifact"), false, move |s: &mut S| {
                        if let Some(p) = art_owner.get(s) {
                            p.reader.toggle_disclosure(&art_key);
                            p.wake();
                        }
                    })
                    .expanded(art_open)
                    .key(format!("mission-reader-toggle-{art_disc}")),
                );
                if art_open {
                    art_block = art_block.child(local_section(
                        panel,
                        scoped,
                        &art_disc,
                        "missions.control.artifact",
                        &pretty,
                        true,
                        true,
                    ));
                }
                block = block.child(art_block);
            }
        }
    }
    body.child(block)
}

#[allow(clippy::too_many_arguments)]
fn render_report<S: 'static>(
    mut body: El,
    panel: &Panel,
    scoped: &Scoped<S>,
    project_id: &str,
    mission_id: &str,
    report: &Report,
    profiles: Option<&Profiles>,
    auto_compare: bool,
    show_raw_artifact: bool,
    prefix: &str,
    artifact_disc: &str,
) -> El {
    let outcome = t(match report.outcome {
        ReportOutcome::Completed => "missions.control.report.outcome.completed",
        ReportOutcome::Blocked => "missions.control.report.outcome.blocked",
        ReportOutcome::Failed => "missions.control.report.outcome.failed",
    });
    // BA92: plain text outcome matching Solid `mission-task-reader.tsx:77` (`<p>{outcome}</p>`),
    // never a status badge pill.
    body = body.child(mtheme::reader_status_line(outcome));
    if report.is_late() {
        body = body.child(
            text(t("missions.control.report.late"))
                .text_role(TextRole::Small)
                .wrap_anywhere(),
        );
    }
    let summary_section = format!("{prefix}-summary");
    if report.body("summary").is_some_and(|b| b.characters > 0) {
        body = body.child(remote_section(
            panel,
            scoped,
            &summary_section,
            "missions.control.summary",
            project_id,
            mission_id,
            ContentSelector::report(report.id.clone(), "summary"),
            false,
        ));
    } else if let Some(excerpt) = report.excerpt()
        && !excerpt.is_empty()
    {
        body = body.child(local_section(
            panel,
            scoped,
            &summary_section,
            "missions.control.summary",
            excerpt,
            false,
            true,
        ));
    }
    if report.body("next").is_some_and(|b| b.characters > 2) {
        body = body.child(json_list_section(
            panel,
            scoped,
            &format!("{prefix}-next"),
            "missions.control.report.next",
            project_id,
            mission_id,
            ContentSelector::report(report.id.clone(), "next"),
        ));
    }
    if report.body("evidence").is_some_and(|b| b.characters > 2) {
        body = body.child(json_list_section(
            panel,
            scoped,
            &format!("{prefix}-evidence"),
            "missions.control.report.evidence",
            project_id,
            mission_id,
            ContentSelector::report(report.id.clone(), "evidence"),
        ));
    }
    if report.body("artifact").is_some_and(|b| b.characters > 0) {
        let selector = ContentSelector::report(report.id.clone(), "artifact");
        let loaded_compare = panel
            .reader
            .body_view(project_id, mission_id, &selector)
            .body
            .filter(|b| b.utf16_len >= b.characters)
            .and_then(|b| serde_json::from_str::<serde_json::Value>(&b.text).ok())
            .and_then(|val| CompareArtifact::parse(&val));
        if let Some(compare) = loaded_compare {
            body = body.child(render_compare_artifact(
                panel, scoped, &report.id, &compare, profiles,
            ));
        } else if auto_compare {
            let view = panel.reader.body_view(project_id, mission_id, &selector);
            let key = (project_id.to_owned(), mission_id.to_owned(), selector);
            body = body.child(body_status_note(view.status, key, artifact_disc, scoped));
        } else if show_raw_artifact {
            let open = panel.reader.is_disclosure_open(artifact_disc);
            let toggle_owner = scoped.clone();
            let toggle_disc = artifact_disc.to_owned();
            let mut block = col().full_width().separate(Space::Xs).child(
                mtheme::reader_disclosure_trigger(
                    t("missions.control.artifact"),
                    open,
                    move |s: &mut S, tx| {
                        if let Some(p) = toggle_owner.get(s) {
                            p.reader.toggle_disclosure(&toggle_disc);
                            p.wake();
                            tx.instant();
                        }
                    },
                )
                .key(format!("mission-reader-toggle-{artifact_disc}")),
            );
            if open {
                block = block.child(remote_section(
                    panel,
                    scoped,
                    artifact_disc,
                    "missions.control.artifact",
                    project_id,
                    mission_id,
                    selector,
                    true,
                ));
            }
            body = body.child(block);
        }
    }
    body
}
