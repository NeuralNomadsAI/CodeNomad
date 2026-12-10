//! Inline `launch.when` and calendar configuration editor view.
use super::editor::{CalendarEditor, CriterionDraft, CriterionKind, ScheduleDraft, SchedulePicker};
use crate::{
    missions::{briefs::Editor as BriefEditor, briefs_view, view::Scoped},
    strings::{locale, t},
};
use codenomad_client::missions::{
    CriteriaStructure, CriterionConnector, LaunchCriterion, LaunchPolicy,
    MISSION_LAUNCH_CRITERIA_MAX, RepositoryEvent, RepositoryProvider,
};
use rune::{El, col, edit::TextEdit, text};
use rune_theme_codenomad::{
    Space, TextRole, catalogue, field_kit,
    file_row_actions::icons as row_icons,
    git_panel::{
        self as theme,
        ButtonLook::{Flat, Submit, WithIcon},
    },
    layout::{self, Layout},
    settings as chrome,
};

const ALL_PROVIDERS: [RepositoryProvider; 3] = [
    RepositoryProvider::Github,
    RepositoryProvider::Gitlab,
    RepositoryProvider::Gitea,
];

const ALL_EVENTS: [RepositoryEvent; 3] = [
    RepositoryEvent::PullRequestCreated,
    RepositoryEvent::PullRequestMerged,
    RepositoryEvent::IssueCreated,
];

pub(super) fn editor_view<S: 'static>(
    editor: &CalendarEditor,
    busy: bool,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> El {
    let dark = layout::dark();
    let title_owner = owner.clone();
    let objective_owner = owner.clone();
    let objective_submit = owner.clone();
    let notes_owner = owner.clone();
    let notes_submit = owner.clone();
    let brief_target = BriefEditor::Calendar(editor.calendar_id.clone());

    let title_field = layout::hinted_field(&editor.title, t("missions.create.title"))
        .label(t("missions.create.title"))
        .disabled(busy)
        .on_edit(move |state: &mut S| {
            let (panel, fallback) = title_owner.get(state);
            panel
                .and_then(|panel| panel.calendars.editor.as_mut())
                .map_or(fallback, |ed| &mut ed.title)
        })
        .build(&field_kit(dark))
        .key("mission-calendar-edit-title");

    let objective_field =
        layout::hinted_textarea(&editor.objective, t("missions.create.objectivePlaceholder"))
            .label(t("missions.create.objective"))
            .disabled(busy)
            .on_edit(move |state: &mut S| {
                let (panel, fallback) = objective_owner.get(state);
                panel
                    .and_then(|panel| panel.calendars.editor.as_mut())
                    .map_or(fallback, |ed| &mut ed.objective)
            })
            .on_submit(move |state: &mut S, _| {
                if let Some(panel) = objective_submit.get(state).0
                    && let Some(ed) = panel.calendars.editor.as_mut()
                {
                    ed.objective.insert("\n");
                }
            })
            .build(&field_kit(dark))
            .key("mission-calendar-edit-objective");

    let notes_field = layout::hinted_textarea(&editor.notes, t("missions.control.notes"))
        .label(t("missions.control.notes"))
        .disabled(busy)
        .on_edit(move |state: &mut S| {
            let (panel, fallback) = notes_owner.get(state);
            panel
                .and_then(|panel| panel.calendars.editor.as_mut())
                .map_or(fallback, |ed| &mut ed.notes)
        })
        .on_submit(move |state: &mut S, _| {
            if let Some(panel) = notes_submit.get(state).0
                && let Some(ed) = panel.calendars.editor.as_mut()
            {
                ed.notes.insert("\n");
            }
        })
        .build(&field_kit(dark))
        .key("mission-calendar-edit-notes");

    let mut form = col()
        .full_width()
        .pad(Space::Sm)
        .separate(Space::Sm)
        .key("mission-calendar-editor")
        .role("region")
        .label(t("missions.control.edit"))
        .child(briefs_view::choose_button(
            brief_target.clone(),
            busy,
            owner.clone(),
        ))
        .child(title_field)
        .child(objective_field)
        .child(notes_field)
        .child(schedule_view(&editor.schedule, busy, owner.clone(), layers));

    if let Some(error_key) = editor.validation_error {
        form = form.child(theme::note(t(error_key), "alert").key("mission-calendar-edit-error"));
    }

    let save_owner = owner.clone();
    let save_brief = briefs_view::save_button(
        brief_target,
        busy || editor.objective.text.trim().is_empty(),
        owner.clone(),
    );
    let cancel_owner = owner;
    form.child(
        layout::action_row()
            .child(save_brief)
            .child(
                theme::button(
                    t("missions.control.save"),
                    Submit,
                    busy,
                    move |state, tx| {
                        if let Some(panel) = save_owner.get(state).0 {
                            panel.save_calendar_editor();
                            tx.instant();
                        }
                    },
                )
                .key("mission-calendar-save"),
            )
            .child(
                theme::button(
                    t("missions.control.cancel"),
                    Flat,
                    busy,
                    move |state, tx| {
                        if let Some(panel) = cancel_owner.get(state).0 {
                            panel.calendars.close_editor();
                            panel.briefs.close();
                            tx.instant();
                        }
                    },
                )
                .key("mission-calendar-cancel"),
            ),
    )
}

pub(in crate::missions) fn schedule_view<S: 'static>(
    schedule: &ScheduleDraft,
    busy: bool,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> El {
    let mut form = col().full_width().separate(Space::Sm);
    if schedule.retained_opaque {
        let replace_owner = owner.clone();
        form = form
            .child(theme::note(
                t("missions.scheduling.retained.retired"),
                "status",
            ))
            .child(
                layout::action_row().child(
                    theme::button(
                        t("missions.scheduling.retained.replace"),
                        Flat,
                        busy,
                        move |state, tx| {
                            if let Some(panel) = replace_owner.get(state).0
                                && let Some(ed) = panel.calendar_criteria_mut()
                            {
                                ed.replace_retained();
                                tx.instant();
                            }
                        },
                    )
                    .key("mission-calendar-replace-retained"),
                ),
            );
    } else {
        let structure = preview_structure(&schedule.criteria);
        let count = schedule.criteria.len();
        for (index, draft) in schedule.criteria.iter().enumerate() {
            let connector = (index > 0).then(|| structure.connectors[index - 1]);
            form = form.child(criterion_card(
                draft,
                index,
                count,
                connector,
                schedule.open_picker,
                busy,
                owner.clone(),
                layers,
            ));
        }
        let add_owner = owner.clone();
        form = form.child(
            layout::action_row().child(
                theme::button(
                    t("missions.scheduling.addCriterion"),
                    WithIcon(&theme::PLUS),
                    busy || count >= MISSION_LAUNCH_CRITERIA_MAX,
                    move |state, tx| {
                        if let Some(panel) = add_owner.get(state).0
                            && let Some(ed) = panel.calendar_criteria_mut()
                        {
                            ed.add_criterion();
                            tx.instant();
                        }
                    },
                )
                .key("mission-calendar-add-criterion"),
            ),
        );
    }

    form
}

fn preview_structure(criteria: &[CriterionDraft]) -> CriteriaStructure {
    let stub = LaunchPolicy {
        when: criteria
            .iter()
            .map(|draft| match draft.kind {
                CriterionKind::Cron => LaunchCriterion::Cron {
                    expression: String::new(),
                    zone: String::new(),
                },
                _ => LaunchCriterion::FilesChanged { paths: Vec::new() },
            })
            .collect(),
    };
    stub.structure()
}

#[allow(clippy::too_many_arguments)]
fn criterion_card<S: 'static>(
    draft: &CriterionDraft,
    index: usize,
    total: usize,
    connector: Option<CriterionConnector>,
    open_picker: Option<SchedulePicker>,
    busy: bool,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> El {
    let loc = locale();
    let number = (index + 1).to_string();
    let heading = catalogue::format(loc, "missions.scheduling.criterion", &[("number", &number)]);
    let title_line = match connector {
        Some(conn) => {
            let conn_label = t(match conn {
                CriterionConnector::Or | CriterionConnector::Else => {
                    "missions.scheduling.connector.or"
                }
                CriterionConnector::If => "missions.scheduling.connector.if",
            });
            format!("{conn_label} · {heading}")
        }
        None => heading,
    };

    let kind_label = catalogue::format(
        loc,
        "missions.scheduling.criterionKind",
        &[("number", &number)],
    );
    let kind_labels: Vec<&'static str> = CriterionKind::ALL
        .iter()
        .map(|kind| t(kind.label_key()))
        .collect();
    let kind_text = t(draft.kind.label_key());
    let kind_picker_id = SchedulePicker::Kind(index);
    let kind_open = open_picker == Some(kind_picker_id) && !busy;
    let kind_toggle_owner = owner.clone();
    let kind_close_owner = owner.clone();
    let kind_choose_owner = owner.clone();
    let kind_select = chrome::full_picker(
        &format!("mission-calendar-criterion-kind-{index}"),
        &kind_label,
        &kind_labels,
    )
    .current(Some(kind_text))
    .disabled(busy)
    .open(kind_open)
    .on_toggle(move |state: &mut S| {
        if let Some(panel) = kind_toggle_owner.get(state).0
            && let Some(schedule) = panel.calendar_criteria_mut()
        {
            schedule.open_picker = (!kind_open).then_some(kind_picker_id);
        }
    })
    .on_close(move |state: &mut S| {
        if let Some(panel) = kind_close_owner.get(state).0
            && let Some(schedule) = panel.calendar_criteria_mut()
        {
            schedule.open_picker = None;
        }
    })
    .on_choose(move |state: &mut S, value, _| {
        if let Some(panel) = kind_choose_owner.get(state).0
            && let Some(schedule) = panel.calendar_criteria_mut()
        {
            schedule.open_picker = None;
            if let Some(next) = CriterionKind::ALL
                .iter()
                .copied()
                .find(|kind| t(kind.label_key()) == value)
                && let Some(row) = schedule.criteria.get_mut(index)
            {
                row.switch_kind(next, &schedule.default_zone);
            }
        }
    });
    let kind_picker = chrome::build_picker(kind_select, layers);

    let mut header_actions = layout::action_row();

    if total > 1 {
        let up_owner = owner.clone();
        let down_owner = owner.clone();
        let move_label = catalogue::format(
            loc,
            "missions.scheduling.dragHandle",
            &[("number", &number)],
        );
        header_actions = header_actions
            .child(
                layout::button_tx("↑", busy || index == 0, move |state, tx| {
                    if let Some(panel) = up_owner.get(state).0
                        && let Some(ed) = panel.calendar_criteria_mut()
                    {
                        ed.move_criterion(index, -1);
                        tx.instant();
                    }
                })
                .label(format!("{move_label} ↑"))
                .key(format!("mission-calendar-criterion-up-{index}")),
            )
            .child(
                layout::button_tx("↓", busy || index + 1 >= total, move |state, tx| {
                    if let Some(panel) = down_owner.get(state).0
                        && let Some(ed) = panel.calendar_criteria_mut()
                    {
                        ed.move_criterion(index, 1);
                        tx.instant();
                    }
                })
                .label(format!("{move_label} ↓"))
                .key(format!("mission-calendar-criterion-down-{index}")),
            );
    }

    let remove_owner = owner.clone();
    let remove_label = catalogue::format(
        loc,
        "missions.scheduling.removeCriterion",
        &[("number", &number)],
    );
    header_actions = header_actions.child(
        theme::danger_icon_button(
            &row_icons::TRASH,
            remove_label,
            busy || total <= 1,
            move |state, tx| {
                if let Some(panel) = remove_owner.get(state).0
                    && let Some(ed) = panel.calendar_criteria_mut()
                {
                    ed.remove_criterion(index);
                    tx.instant();
                }
            },
        )
        .key(format!("mission-calendar-criterion-remove-{index}")),
    );

    let card = theme::context()
        .key(format!("mission-calendar-criterion-{index}"))
        .child(text(title_line).text_role(TextRole::Small).wrap_anywhere())
        .child(kind_picker)
        .child(header_actions);

    criterion_fields(card, draft, index, open_picker, busy, owner, layers)
}

#[allow(clippy::too_many_arguments)]
fn criterion_fields<S: 'static>(
    card: El,
    draft: &CriterionDraft,
    index: usize,
    open_picker: Option<SchedulePicker>,
    busy: bool,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> El {
    match draft.kind {
        CriterionKind::Cron => card
            .child(criterion_field(
                &draft.primary,
                t("missions.scheduling.cron"),
                format!("mission-calendar-criterion-primary-{index}"),
                owner.clone(),
                index,
                busy,
                |row| &mut row.primary,
            ))
            .child(criterion_field(
                &draft.secondary,
                t("missions.scheduling.zone"),
                format!("mission-calendar-criterion-secondary-{index}"),
                owner,
                index,
                busy,
                |row| &mut row.secondary,
            )),
        CriterionKind::FilesChanged => card.child(criterion_field(
            &draft.primary,
            t("missions.scheduling.files"),
            format!("mission-calendar-criterion-primary-{index}"),
            owner,
            index,
            busy,
            |row| &mut row.primary,
        )),
        CriterionKind::BranchCommits => card
            .child(criterion_field(
                &draft.primary,
                t("missions.scheduling.repository.repository"),
                format!("mission-calendar-criterion-primary-{index}"),
                owner.clone(),
                index,
                busy,
                |row| &mut row.primary,
            ))
            .child(criterion_field(
                &draft.secondary,
                t("missions.scheduling.repository.branch"),
                format!("mission-calendar-criterion-secondary-{index}"),
                owner,
                index,
                busy,
                |row| &mut row.secondary,
            )),
        CriterionKind::GithubNotification => card.child(criterion_field(
            &draft.primary,
            t("missions.scheduling.github.repositoryOptional"),
            format!("mission-calendar-criterion-primary-{index}"),
            owner,
            index,
            busy,
            |row| &mut row.primary,
        )),
        CriterionKind::GithubSecurityAlert => card.child(criterion_field(
            &draft.primary,
            t("missions.scheduling.github.repository"),
            format!("mission-calendar-criterion-primary-{index}"),
            owner,
            index,
            busy,
            |row| &mut row.primary,
        )),
        CriterionKind::GithubPullRequest | CriterionKind::GithubIssue => card
            .child(criterion_field(
                &draft.primary,
                t("missions.scheduling.github.repository"),
                format!("mission-calendar-criterion-primary-{index}"),
                owner.clone(),
                index,
                busy,
                |row| &mut row.primary,
            ))
            .child(criterion_field(
                &draft.secondary,
                t("missions.scheduling.github.author"),
                format!("mission-calendar-criterion-secondary-{index}"),
                owner,
                index,
                busy,
                |row| &mut row.secondary,
            )),
        CriterionKind::RepositoryActivity => {
            let provider_picker = build_provider_picker(
                draft.provider,
                index,
                open_picker,
                busy,
                owner.clone(),
                layers,
            );
            let event_picker = build_event_picker(
                draft.provider,
                draft.event,
                index,
                open_picker,
                busy,
                owner.clone(),
                layers,
            );
            card.child(provider_picker)
                .child(event_picker)
                .child(criterion_field(
                    &draft.host,
                    t("missions.scheduling.repository.git"),
                    format!("mission-calendar-criterion-host-{index}"),
                    owner.clone(),
                    index,
                    busy,
                    |row| &mut row.host,
                ))
                .child(criterion_field(
                    &draft.primary,
                    t("missions.scheduling.repository.repository"),
                    format!("mission-calendar-criterion-primary-{index}"),
                    owner.clone(),
                    index,
                    busy,
                    |row| &mut row.primary,
                ))
                .child(criterion_field(
                    &draft.author,
                    t("missions.scheduling.github.author"),
                    format!("mission-calendar-criterion-author-{index}"),
                    owner,
                    index,
                    busy,
                    |row| &mut row.author,
                ))
        }
        CriterionKind::RemoteBranchCommits => {
            let provider_picker = build_provider_picker(
                draft.provider,
                index,
                open_picker,
                busy,
                owner.clone(),
                layers,
            );
            card.child(provider_picker)
                .child(criterion_field(
                    &draft.host,
                    t("missions.scheduling.repository.git"),
                    format!("mission-calendar-criterion-host-{index}"),
                    owner.clone(),
                    index,
                    busy,
                    |row| &mut row.host,
                ))
                .child(criterion_field(
                    &draft.primary,
                    t("missions.scheduling.repository.repository"),
                    format!("mission-calendar-criterion-primary-{index}"),
                    owner.clone(),
                    index,
                    busy,
                    |row| &mut row.primary,
                ))
                .child(criterion_field(
                    &draft.secondary,
                    t("missions.scheduling.repository.branch"),
                    format!("mission-calendar-criterion-secondary-{index}"),
                    owner,
                    index,
                    busy,
                    |row| &mut row.secondary,
                ))
        }
    }
}

fn build_provider_picker<S: 'static>(
    current: RepositoryProvider,
    index: usize,
    open_picker: Option<SchedulePicker>,
    busy: bool,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> El {
    let labels: Vec<&'static str> = ALL_PROVIDERS
        .iter()
        .map(|provider| t(provider_label_key(*provider)))
        .collect();
    let picker_id = SchedulePicker::Provider(index);
    let is_open = open_picker == Some(picker_id) && !busy;
    let toggle_owner = owner.clone();
    let close_owner = owner.clone();
    let choose_owner = owner;
    let control = chrome::full_picker(
        &format!("mission-calendar-criterion-provider-{index}"),
        t("missions.scheduling.repository.git"),
        &labels,
    )
    .current(Some(t(provider_label_key(current))))
    .disabled(busy)
    .open(is_open)
    .on_toggle(move |state: &mut S| {
        if let Some(panel) = toggle_owner.get(state).0
            && let Some(schedule) = panel.calendar_criteria_mut()
        {
            schedule.open_picker = (!is_open).then_some(picker_id);
        }
    })
    .on_close(move |state: &mut S| {
        if let Some(panel) = close_owner.get(state).0
            && let Some(schedule) = panel.calendar_criteria_mut()
        {
            schedule.open_picker = None;
        }
    })
    .on_choose(move |state: &mut S, value, _| {
        if let Some(panel) = choose_owner.get(state).0
            && let Some(schedule) = panel.calendar_criteria_mut()
        {
            schedule.open_picker = None;
            if let Some(provider) = ALL_PROVIDERS
                .iter()
                .copied()
                .find(|p| t(provider_label_key(*p)) == value)
                && let Some(row) = schedule.criteria.get_mut(index)
            {
                row.provider = provider;
            }
        }
    });
    chrome::build_picker(control, layers)
}

fn build_event_picker<S: 'static>(
    provider: RepositoryProvider,
    current: RepositoryEvent,
    index: usize,
    open_picker: Option<SchedulePicker>,
    busy: bool,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> El {
    let labels: Vec<&'static str> = ALL_EVENTS
        .iter()
        .map(|event| t(repository_event_key(provider, *event)))
        .collect();
    let picker_id = SchedulePicker::Event(index);
    let is_open = open_picker == Some(picker_id) && !busy;
    let toggle_owner = owner.clone();
    let close_owner = owner.clone();
    let choose_owner = owner;
    let control = chrome::full_picker(
        &format!("mission-calendar-criterion-event-{index}"),
        t("missions.scheduling.condition.repository-activity"),
        &labels,
    )
    .current(Some(t(repository_event_key(provider, current))))
    .disabled(busy)
    .open(is_open)
    .on_toggle(move |state: &mut S| {
        if let Some(panel) = toggle_owner.get(state).0
            && let Some(schedule) = panel.calendar_criteria_mut()
        {
            schedule.open_picker = (!is_open).then_some(picker_id);
        }
    })
    .on_close(move |state: &mut S| {
        if let Some(panel) = close_owner.get(state).0
            && let Some(schedule) = panel.calendar_criteria_mut()
        {
            schedule.open_picker = None;
        }
    })
    .on_choose(move |state: &mut S, value, _| {
        if let Some(panel) = choose_owner.get(state).0
            && let Some(schedule) = panel.calendar_criteria_mut()
        {
            schedule.open_picker = None;
            if let Some(event) = ALL_EVENTS
                .iter()
                .copied()
                .find(|e| t(repository_event_key(provider, *e)) == value)
                && let Some(row) = schedule.criteria.get_mut(index)
            {
                row.event = event;
            }
        }
    });
    chrome::build_picker(control, layers)
}

fn criterion_field<S: 'static>(
    edit: &TextEdit,
    label: &'static str,
    key: String,
    owner: Scoped<S>,
    index: usize,
    busy: bool,
    select: fn(&mut CriterionDraft) -> &mut TextEdit,
) -> El {
    layout::hinted_field(edit, label)
        .label(label)
        .disabled(busy)
        .on_edit(move |state: &mut S| {
            let (panel, fallback) = owner.get(state);
            panel
                .and_then(|panel| panel.calendar_criteria_mut())
                .and_then(|ed| ed.criteria.get_mut(index))
                .map_or(fallback, select)
        })
        .build(&field_kit(layout::dark()))
        .key(key)
}

fn provider_label_key(provider: RepositoryProvider) -> &'static str {
    match provider {
        RepositoryProvider::Github => "missions.scheduling.repository.provider.github",
        RepositoryProvider::Gitlab => "missions.scheduling.repository.provider.gitlab",
        RepositoryProvider::Gitea => "missions.scheduling.repository.provider.gitea",
    }
}

fn repository_event_key(provider: RepositoryProvider, event: RepositoryEvent) -> &'static str {
    match (provider, event) {
        (RepositoryProvider::Gitlab, RepositoryEvent::PullRequestCreated) => {
            "missions.scheduling.repository.merge.pull-request-created"
        }
        (RepositoryProvider::Gitlab, RepositoryEvent::PullRequestMerged) => {
            "missions.scheduling.repository.merge.pull-request-merged"
        }
        (RepositoryProvider::Gitlab, RepositoryEvent::IssueCreated) => {
            "missions.scheduling.repository.merge.issue-created"
        }
        (_, RepositoryEvent::PullRequestCreated) => {
            "missions.scheduling.repository.pull.pull-request-created"
        }
        (_, RepositoryEvent::PullRequestMerged) => {
            "missions.scheduling.repository.pull.pull-request-merged"
        }
        (_, RepositoryEvent::IssueCreated) => "missions.scheduling.repository.pull.issue-created",
    }
}
