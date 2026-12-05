use super::{
    super::{
        detail::Snapshot,
        directory::{Panel, SelectedTask},
        task_rows::role_label,
    },
    BodyStatus, MAX_WHOLE_BODY_UNITS,
    compare_view::render_compare_artifact,
    coordinator_readout_report, current_task_report,
    overview_view::{actor_activity_label_key, task_status_label_key},
    sections::{body_status_note, json_list_section, local_section, remote_section},
    task_history_reports,
    view::Scoped,
};
use crate::strings::{locale, t};
use codenomad_client::missions::{
    CompareArtifact, ContentSelector, FullTaskReport, Profiles, Report, ReportOutcome, Task,
    TaskStatus,
};
use rune::{El, Tx, col, text};
use rune_theme_codenomad::{
    Space, TextRole, catalogue, git_panel as theme,
    layout::{self, Layout},
    missions as mtheme,
};
use std::collections::HashSet;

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
                    mtheme::reader_disclosure_trigger(&label, open, move |s: &mut S, _tx| {
                        if let Some(p) = toggle_owner.get(s) {
                            p.reader.toggle_disclosure(&toggle_id);
                            p.wake();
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
                move |s: &mut S, _tx| {
                    if let Some(p) = toggle_owner.get(s) {
                        p.reader.toggle_disclosure("task-brief");
                        p.wake();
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
            move |s: &mut S, _tx| {
                if let Some(p) = tech_owner.get(s) {
                    p.reader.toggle_disclosure("task-technical");
                    p.wake();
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
        mtheme::reader_disclosure_trigger(&label, open, move |s: &mut S, _tx| {
            if let Some(p) = toggle_owner.get(s) {
                p.reader.toggle_disclosure(&toggle_id);
                p.wake();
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
                    move |s: &mut S, _tx| {
                        if let Some(p) = toggle_owner.get(s) {
                            p.reader.toggle_disclosure(&toggle_disc);
                            p.wake();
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
