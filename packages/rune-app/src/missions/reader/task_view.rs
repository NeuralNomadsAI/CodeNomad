use super::{
    super::{detail::Snapshot, directory::Panel},
    BodyStatus,
    compare_view::render_compare_artifact,
    current_task_report,
    overview_view::{reader_task_link, task_display_name, task_status_label_key},
    sections::{body_status_note, json_list_section, local_section, remote_section},
    task_history_reports,
    task_meta::{render_assignment_disclosure, render_attempt_facts},
    view::Scoped,
};
use crate::strings::{locale, role_label, t};
use codenomad_client::missions::{
    CompareArtifact, ContentSelector, FullTaskReport, Profiles, Report, ReportOutcome, Task,
    TaskStatus,
};
use rune::{El, Tx, col, text};
use rune_theme_codenomad::{
    Space, TextRole, catalogue,
    layout::{self, Layout},
    missions as mtheme,
};
use std::{borrow::Cow, collections::HashSet};

pub(super) fn disclosure_trigger<S: 'static>(
    disc_id: &str,
    label: &str,
    open: bool,
    scoped: &Scoped<S>,
) -> El {
    let toggle_owner = scoped.clone();
    let toggle_id = disc_id.to_owned();
    mtheme::reader_disclosure_trigger(label, open, move |s: &mut S, _tx| {
        if let Some(p) = toggle_owner.get(s) {
            p.reader.toggle_disclosure(&toggle_id);
            p.wake();
        }
    })
    .key(format!("mission-reader-toggle-{disc_id}"))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn task_body<S: 'static>(
    mut body: El,
    panel: &Panel,
    snapshot: &Snapshot,
    project_id: &str,
    mission_id: &str,
    task: &Task,
    scoped: &Scoped<S>,
) -> El {
    let profiles = snapshot.header.root.profiles();
    let current = current_task_report(task);

    body = render_task_outcome(
        body,
        panel,
        project_id,
        mission_id,
        task,
        current,
        profiles.as_ref(),
        scoped,
    );
    if let Some(facts) = render_attempt_facts(task, current) {
        body = body.child(facts);
    }
    body = render_task_dependencies(body, snapshot, mission_id, task, scoped);
    body = render_task_history(
        body,
        panel,
        snapshot,
        project_id,
        mission_id,
        task,
        current,
        profiles.as_ref(),
        scoped,
    );
    if let Some(assignment) =
        render_assignment_disclosure(panel, project_id, mission_id, task, scoped)
    {
        body = body.child(assignment);
    }
    body = render_task_brief(body, panel, project_id, mission_id, task, scoped);
    render_task_technical_details(body, panel, project_id, mission_id, task, current, scoped)
}

#[allow(clippy::too_many_arguments)]
fn render_task_outcome<S: 'static>(
    mut body: El,
    panel: &Panel,
    project_id: &str,
    mission_id: &str,
    task: &Task,
    current: Option<&Report>,
    profiles: Option<&Profiles>,
    scoped: &Scoped<S>,
) -> El {
    // 1. Outcome / status in plain text + Summary / Next / Evidence prose (`mission-task-reader.tsx:65-80`).
    if let Some(report) = current {
        render_report(
            body,
            panel,
            scoped,
            project_id,
            mission_id,
            report,
            profiles,
            task.role() == "comparator",
            false,
            "report",
            "report-artifact",
        )
    } else if task.status == TaskStatus::Completed {
        let base = t("missionsPanel.task.done");
        let label = if task.retired() {
            Cow::Owned(format!("{base} · {}", t("missionsPanel.task.retired")))
        } else {
            Cow::Borrowed(base)
        };
        body.child(mtheme::reader_status_line(&label))
    } else {
        if matches!(task.status, TaskStatus::Blocked | TaskStatus::NeedsInput) {
            let base = t(task_status_label_key(task));
            let label = if task.retired() {
                Cow::Owned(format!("{base} · {}", t("missionsPanel.task.retired")))
            } else {
                Cow::Borrowed(base)
            };
            body = body.child(mtheme::reader_status_line(&label));
        }
        body.child(mtheme::reader_status_line(t(
            "missions.progress.noTaskResult",
        )))
    }
}

fn render_task_dependencies<S: 'static>(
    body: El,
    snapshot: &Snapshot,
    mission_id: &str,
    task: &Task,
    scoped: &Scoped<S>,
) -> El {
    // 2. Dependencies (`blockedBy`, `unblocks`, omitted dependents — `mission-task-reader.tsx:81-87`).
    let unblocks: Vec<&Task> =
        if task.retired() || matches!(task.status, TaskStatus::Completed | TaskStatus::Withdrawn) {
            Vec::new()
        } else {
            snapshot
                .tasks
                .iter()
                .filter(|other| {
                    other.blocked_by.iter().any(|k| k == &task.key)
                        && !other.retired()
                        && other.status != TaskStatus::Withdrawn
                })
                .collect()
        };
    if task.blocked_by.is_empty() && unblocks.is_empty() {
        return body;
    }

    let mut deps = col().full_width().separate(Space::Xxs);
    for dep_key in &task.blocked_by {
        let target = snapshot.tasks.find_by_key(dep_key);
        let name = target.map(task_display_name).unwrap_or(dep_key.as_str());
        let label = catalogue::format(
            locale(),
            "missions.control.task.blockedBy",
            &[("tasks", name)],
        );
        deps = deps.child(reader_task_link(
            &label,
            format!("mission-reader-dep-{dep_key}"),
            mission_id,
            target,
            dep_key,
            scoped,
        ));
    }
    for other in &unblocks {
        let name = task_display_name(other);
        let label = catalogue::format(
            locale(),
            "missionsPanel.task.unblocks",
            &[("tasks", name), ("task", name)],
        );
        deps = deps.child(reader_task_link(
            &label,
            format!("mission-reader-unblocks-{}", other.key),
            mission_id,
            Some(other),
            &other.key,
            scoped,
        ));
    }
    body.child(deps)
}

#[allow(clippy::too_many_arguments)]
fn render_task_history<S: 'static>(
    mut body: El,
    panel: &Panel,
    snapshot: &Snapshot,
    project_id: &str,
    mission_id: &str,
    task: &Task,
    current: Option<&Report>,
    profiles: Option<&Profiles>,
    scoped: &Scoped<S>,
) -> El {
    // 3. Previous and late results (`mission-task-reader.tsx:88-119`).
    let current_id = current.map(|r| r.id.as_str());
    let compact_history = task_history_reports(snapshot, task);
    let loaded_total = compact_history.len() as u64 + u64::from(current.is_some());
    let omitted_history = task.report_count.saturating_sub(loaded_total);
    if compact_history.is_empty() && omitted_history == 0 {
        return body;
    }

    let all_history_open = panel.reader.is_disclosure_open("task-all-history");
    let full_history_selector = ContentSelector::task(task.key.clone(), "reports");
    let full_history_view = all_history_open.then(|| {
        panel
            .reader
            .body_view(project_id, mission_id, &full_history_selector)
    });
    let history_text = full_history_view.and_then(|view| view.text);
    let full_history: Option<Vec<FullTaskReport>> = history_text
        .and_then(|text| serde_json::from_str::<Vec<FullTaskReport>>(text).ok())
        .filter(|list| {
            let mut ids = HashSet::with_capacity(list.len());
            list.iter().all(|r| ids.insert(r.id.as_str()))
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
    if let Some(view) = full_history_view
        && (full_history.is_none() || view.status == BodyStatus::Error)
    {
        let status = if history_text.is_some() && full_history.is_none() {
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
            body = render_full_history_item(body, panel, scoped, report, profiles);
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
            let mut block = col()
                .full_width()
                .separate(Space::Xs)
                .child(disclosure_trigger(&disc_id, &label, open, scoped));
            if open {
                block = render_report(
                    block,
                    panel,
                    scoped,
                    project_id,
                    mission_id,
                    report,
                    profiles,
                    false,
                    true,
                    &format!("history-{}", report.id),
                    &format!("report-artifact-{}", report.id),
                );
            }
            body = body.child(block);
        }
    }
    body
}

fn render_task_brief<S: 'static>(
    body: El,
    panel: &Panel,
    project_id: &str,
    mission_id: &str,
    task: &Task,
    scoped: &Scoped<S>,
) -> El {
    // 4. Collapsible disclosure 1: `▸ Brief de tâche` (`mission-task-reader.tsx:120-124`).
    if task.body("brief").is_none() {
        return body;
    }
    let open = panel.reader.is_disclosure_open("task-brief");
    let mut block = col()
        .full_width()
        .separate(Space::Xs)
        .child(disclosure_trigger(
            "task-brief",
            t("missions.control.brief"),
            open,
            scoped,
        ));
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
    body.child(block)
}

#[allow(clippy::too_many_arguments)]
fn render_task_technical_details<S: 'static>(
    body: El,
    panel: &Panel,
    project_id: &str,
    mission_id: &str,
    task: &Task,
    current: Option<&Report>,
    scoped: &Scoped<S>,
) -> El {
    // 5. Collapsible disclosure 2: `▸ Détails techniques` (`mission-task-reader.tsx:125-155`).
    let tech_open = panel.reader.is_disclosure_open("task-technical");
    let mut tech_block = col()
        .full_width()
        .separate(Space::Sm)
        .child(disclosure_trigger(
            "task-technical",
            t("missions.control.task.details"),
            tech_open,
            scoped,
        ));
    if !tech_open {
        return body.child(tech_block);
    }

    let role = role_label(task.role());
    let base_status = t(task_status_label_key(task));
    let status_text = if task.retired() && task.status != TaskStatus::Withdrawn {
        Cow::Owned(format!(
            "{base_status} · {}",
            t("missionsPanel.task.retired")
        ))
    } else {
        Cow::Borrowed(base_status)
    };
    tech_block = tech_block
        .child(mtheme::reader_section_heading(t(
            "missions.control.task.details",
        )))
        .child(mtheme::reader_technical_meta(
            &task.key,
            &role,
            &status_text,
        ));

    if (task.retired() || task.status == TaskStatus::Withdrawn) && task.outstanding_execution() {
        tech_block = tech_block.child(
            text(t("missions.control.task.retiredRunning"))
                .role("status")
                .text_role(TextRole::Small)
                .wrap_anywhere(),
        );
    }
    let activity = (
        t("missions.control.activity.title"),
        t("missions.control.activity.state.unknown"),
    );
    tech_block = tech_block
        .child(mtheme::reader_section_heading(t(
            "missions.control.execution.title",
        )))
        .child(mtheme::schedule_facts(&[activity]));

    if let Some(report) = current {
        let outcome = outcome_label(report.outcome);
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
    body.child(tech_block)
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
    let mut block = col()
        .full_width()
        .separate(Space::Xs)
        .child(disclosure_trigger(&disc_id, &label, open, scoped));
    if open {
        let outcome = outcome_label(report.outcome);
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
    let outcome = outcome_label(report.outcome);
    // Plain text outcome matching Solid `mission-task-reader.tsx:77` (`<p>{outcome}</p>`),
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
    if show_raw_artifact {
        for (field, label_key) in [
            ("brief", "missions.control.brief"),
            ("assignment", "missions.playbook.assignment"),
        ] {
            if report.body(field).is_some_and(|b| b.characters > 0) {
                let disc_id = format!("{prefix}-{field}");
                let open = panel.reader.is_disclosure_open(&disc_id);
                let mut block = col()
                    .full_width()
                    .separate(Space::Xs)
                    .child(disclosure_trigger(&disc_id, t(label_key), open, scoped));
                if open {
                    block = block.child(remote_section(
                        panel,
                        scoped,
                        &disc_id,
                        label_key,
                        project_id,
                        mission_id,
                        ContentSelector::report(report.id.clone(), field),
                        false,
                    ));
                }
                body = body.child(block);
            }
        }
    }
    if report.body("artifact").is_some_and(|b| b.characters > 0) {
        let selector = ContentSelector::report(report.id.clone(), "artifact");
        let view = panel.reader.body_view(project_id, mission_id, &selector);
        let loaded_compare = view
            .text
            .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
            .and_then(|val| CompareArtifact::parse(&val));
        if let Some(compare) = loaded_compare {
            body = body.child(render_compare_artifact(
                panel, scoped, &report.id, &compare, profiles,
            ));
        } else if auto_compare && (view.text.is_none() || view.status != BodyStatus::Ready) {
            let key = (project_id.to_owned(), mission_id.to_owned(), selector);
            body = body.child(body_status_note(view.status, key, artifact_disc, scoped));
        } else if show_raw_artifact {
            let open = panel.reader.is_disclosure_open(artifact_disc);
            let mut block = col()
                .full_width()
                .separate(Space::Xs)
                .child(disclosure_trigger(
                    artifact_disc,
                    t("missions.control.artifact"),
                    open,
                    scoped,
                ));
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

fn outcome_label(outcome: ReportOutcome) -> &'static str {
    t(match outcome {
        ReportOutcome::Progress => "missionsPanel.state.inProgress",
        ReportOutcome::Completed => "missions.control.report.outcome.completed",
        ReportOutcome::Blocked => "missions.control.report.outcome.blocked",
        ReportOutcome::Failed => "missions.control.report.outcome.failed",
    })
}
