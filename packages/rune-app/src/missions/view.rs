use super::{
    calendars::summary as cal_summary,
    directory::{Kind, Panel, StagedPrimaryKind, ToolbarStaging},
    questions::OpenQuestion,
    task_rows::{OpenTask, task_conversation_with_actors},
};
use crate::strings::{locale, t};
use codenomad_client::missions::{ActorState, CalendarView, RunState, Status, Summary, Template};
use rune::{El, Tx, edit::TextEdit, text};
use rune_theme_codenomad::{
    Space, TextRole, catalogue, field_kit,
    git_panel::{self as theme, ButtonLook::Flat},
    layout::{self, Layout},
    missions::{self as mtheme, ActionTone, CalloutTone, StatusTone},
    shell,
};
use std::{any::Any, rc::Rc};

type Owner<S> = fn(&mut S) -> (Option<&mut Panel>, &mut TextEdit);

pub(super) struct Scoped<S> {
    owner: Owner<S>,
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
    pub(super) fn get<'a>(&self, state: &'a mut S) -> (Option<&'a mut Panel>, &'a mut TextEdit) {
        let (panel, fallback) = (self.owner)(state);
        (
            panel.filter(|panel| std::rc::Rc::ptr_eq(&panel.scope, &self.scope)),
            fallback,
        )
    }
}

/// Panel content only. The Shell owns its occurrence, visibility and mounting.
#[cfg(test)]
pub(crate) fn panel<S: 'static>(ui: &Panel, owner: Owner<S>) -> El {
    panel_body(ui, owner, rune::el(), None, None, false, |_, _| {})
}

pub(crate) fn panel_body<S: 'static>(
    ui: &Panel,
    owner: Owner<S>,
    actions: El,
    open_task: Option<OpenTask<S>>,
    open_question: Option<OpenQuestion<S>>,
    touch: bool,
    on_reader_open: fn(&mut S, &mut Tx),
) -> El {
    let staged = ui.toolbar_staging.take();
    let heading = t("missions.control.mapLabel");
    let search = t("missionsPanel.picker.search");
    let partial = ui.has_more(Kind::Summaries);
    let scoped = Scoped {
        owner,
        scope: ui.scope.clone(),
    };
    let mut actions = Some(actions);
    let mut list = mtheme::column()
        .key("missions-list")
        .role("list")
        .label(heading);
    let mut shown = false;
    let mut selected_mounted = false;
    for item in ui.shown_rows() {
        shown = true;
        let id = item.id.clone();
        let expand_id = item.id.clone();
        let name = display_row_title(item);
        let name = name.as_ref();
        let selected = ui.selected.as_deref() == Some(&id);
        let row_highlighted = selected
            && ui
                .selected_task
                .as_ref()
                .is_none_or(|st| st.mission_id != id);
        let (_mark, row_status, row_tone, row_flag, programming) = mission_row_state(ui, item);
        let leaf = item.task_count == Some(0) && programming.is_none();
        let expanded = ui.is_mission_expanded(&id);
        let scoped_row = scoped.clone();
        let open_row_question = open_question.clone();
        let scoped_expand = scoped.clone();
        let chevron = (!leaf).then(|| {
            let chevron_label = t(if expanded {
                "missionsPanel.row.collapse"
            } else {
                "missionsPanel.row.expand"
            });
            let key = format!("mission-row-expand-{}", item.id);
            let on_mark = ui.unseen_children_through(item).map(|through| {
                let scoped = scoped.clone();
                let id = item.id.clone();
                Rc::new(move |state: &mut S, tx: &mut Tx| {
                    if let Some(panel) = scoped.get(state).0 {
                        panel.mark_children_read(&id, through);
                        tx.instant();
                    }
                }) as Rc<dyn Fn(&mut S, &mut Tx)>
            });
            mtheme::row_chevron(
                expanded,
                row_highlighted,
                ui.child_activity(item),
                chevron_label,
                Some(mtheme::ChevronRead {
                    key: key.clone(),
                    label: t("sessionList.expand.markRead"),
                    on_mark,
                }),
                move |state, _tx| {
                    if let Some(panel) = scoped_expand.get(state).0 {
                        panel.toggle_mission_expanded(&expand_id);
                    }
                },
            )
            .key(key)
        });
        let desc = row_description(row_status, item, programming);
        list = list.child(mtheme::mission_row(
            format!("mission-row-container-{}", item.id),
            format!("mission-row-{}", item.id),
            row_highlighted,
            chevron,
            row_flag,
            name,
            &desc,
            None,
            row_tone,
            None,
            move |state, tx| {
                if let Some(panel) = scoped_row.get(state).0 {
                    panel.select(&id);
                    if panel.selected.as_deref() == Some(id.as_str())
                        && let (Some(open), Some(question)) =
                            (&open_row_question, panel.selected_question())
                    {
                        open(state, question, tx);
                    }
                    tx.instant();
                }
            },
        ));
        if selected
            && (expanded || leaf)
            && let Some(actions) = actions.take()
        {
            selected_mounted = true;
            list = list.child(mtheme::selected_detail_shell().child(detail(
                ui,
                scoped.clone(),
                actions,
                open_question.clone(),
                on_reader_open,
            )));
        }
    }
    let mut body = mtheme::panel_scroll();
    let mut editor_layers = Vec::new();
    if let Some(brief) = super::briefs_view::view(ui, scoped.clone()) {
        body = body.child(brief);
    }
    if let Some(editor_el) =
        super::one_time_view::view(ui, scoped.clone(), on_reader_open, &mut editor_layers)
    {
        body = body.child(editor_el);
    }
    body = body.child(list);
    if ui.covered(Kind::Summaries) && !shown {
        let empty = if ui.summaries.is_empty() {
            mtheme::empty_state(
                t("missions.control.empty.title"),
                Some(t("missions.control.empty.detail")),
            )
        } else {
            mtheme::empty_state(t("missionsPanel.picker.noMatch"), None)
        };
        body = body.child(empty);
    }
    body = body.child(page_footer(ui, scoped.clone(), Kind::Summaries));
    // Selected mission pinned off-page still shows its detail below the loaded page.
    let selected_on_page = ui
        .selected
        .as_deref()
        .is_some_and(|sel| ui.shown_rows().any(|row| row.id == sel));
    if !selected_on_page
        && !selected_mounted
        && ui.selected.is_some()
        && let Some(actions) = actions.take()
    {
        body = body.child(mtheme::selected_detail_shell().child(detail(
            ui,
            scoped.clone(),
            actions,
            open_question,
            on_reader_open,
        )));
    }
    // Mirrors MissionControl.tsx (`cleanupPending`): only pending cleanups belong in the
    // right panel; settled cleanup history stays in the overview reader.
    let pending_cleanups: Vec<_> = ui
        .cleanups
        .iter()
        .filter(|cleanup| cleanup.pending > 0 || cleanup.document_pending == Some(true))
        .collect();
    if !pending_cleanups.is_empty() {
        let mut cleanups = mtheme::section_band()
            .role("region")
            .label(t("missions.progress.cleanupHistory"))
            .child(shell::panel_title(t("missions.progress.cleanupHistory")).role("heading"));
        for cleanup in &pending_cleanups {
            let counts = catalogue::format(
                locale(),
                "missions.cleanup.counts",
                &[
                    ("removed", &cleanup.removed.to_string()),
                    ("retained", &cleanup.retained.to_string()),
                    ("pending", &cleanup.pending.to_string()),
                ],
            );
            let mut row = mtheme::inset_box()
                .key(format!(
                    "mission-cleanup-{}-{}",
                    cleanup.mission_id, cleanup.deletion_id
                ))
                .child(
                    text(&cleanup.objective)
                        .text_role(TextRole::Small)
                        .wrap_anywhere(),
                )
                .child(text(&counts).text_role(TextRole::Small).wrap_anywhere());
            if cleanup.document_pending == Some(true) {
                row = row.child(mtheme::callout(
                    t("missions.cleanup.documentPending"),
                    CalloutTone::Info,
                    "status",
                ));
            }
            let retry_owner = scoped.clone();
            let retry_item = (**cleanup).clone();
            row = row.child(
                layout::action_row().child(
                    theme::button(
                        t("missionsPanel.reader.retry"),
                        Flat,
                        ui.one_time.busy,
                        move |state, tx| {
                            if let Some(panel) = retry_owner.get(state).0 {
                                panel.retry_cleanup(&retry_item);
                                tx.instant();
                            }
                        },
                    )
                    .key(format!(
                        "mission-cleanup-retry-{}-{}",
                        cleanup.mission_id, cleanup.deletion_id
                    )),
                ),
            );
            cleanups = cleanups.child(row);
        }
        body = body.child(cleanups);
    }
    if !pending_cleanups.is_empty()
        || ui.failed(Kind::Cleanups)
        || (ui.busy(Kind::Cleanups) && !ui.busy(Kind::Summaries))
    {
        body = body.child(page_footer(ui, scoped.clone(), Kind::Cleanups));
    }
    if ui.calendars.failed {
        body = body.child(
            mtheme::callout(
                t("missions.control.reader.unavailable"),
                CalloutTone::Warning,
                "alert",
            )
            .key("mission-calendars-error"),
        );
    }
    let refresh = scoped.clone();
    let toolbar_scoped = scoped.clone();
    let mut field = layout::hinted_field(&ui.filter, search)
        .label(search)
        .height(mtheme::search_field_height(touch))
        .input_mode(rune::InputMode::Search);
    if partial {
        field = field.description(t("missionsPanel.pages.searchLoaded"));
    }
    let search_scoped = scoped.clone();
    let field = field
        .on_edit(move |s: &mut S| {
            let (panel, fallback) = search_scoped.get(s);
            panel.map_or(fallback, |panel| &mut panel.filter)
        })
        .build(&field_kit(layout::dark()))
        .key("missions-search");
    let field = if partial {
        field.help(t("missionsPanel.pages.searchLoaded"))
    } else {
        field
    };
    let create_scoped = scoped.clone();
    let create_btn = mtheme::toolbar_icon_button(
        &mtheme::PLUS,
        t("missions.control.create"),
        ActionTone::Neutral,
        ui.one_time.busy || ui.one_time.is_open() || ui.calendars.editor.is_some(),
        false,
        None,
        move |s, tx| {
            if let Some(panel) = create_scoped.get(s).0 {
                panel.open_create_mission();
                tx.instant();
            }
        },
    )
    .key("missions-create");
    let prefs_btn = mtheme::toolbar_icon_button(
        &mtheme::SETTINGS,
        t("missions.preferences.title"),
        ActionTone::Neutral,
        false,
        false,
        None,
        move |s: &mut S, tx| {
            if let Some(app_state) = (s as &mut dyn Any).downcast_mut::<crate::State>() {
                crate::settings::open_preferences(app_state);
                tx.instant();
            }
        },
    )
    .key("missions-preferences");
    let refresh_btn = mtheme::toolbar_icon_button(
        &mtheme::REFRESH_CW,
        t("missions.control.refresh"),
        ActionTone::Neutral,
        false,
        false,
        None,
        move |s, tx| {
            if let Some(panel) = refresh.get(s).0 {
                panel.refresh();
                tx.instant();
            }
        },
    )
    .key("missions-refresh");
    let (selection_toolbar, overflow_overlay) = build_selection_toolbar(
        ui,
        toolbar_scoped,
        staged,
        open_task.clone(),
        on_reader_open,
    );
    let search_field = (!ui.summaries.is_empty()).then_some(field);
    let panel = mtheme::panel()
        .key("missions-panel")
        .role("region")
        .label(heading)
        .child(mtheme::header_band(
            t("missionsPanel.picker.actions"),
            create_btn,
            prefs_btn,
            refresh_btn,
            selection_toolbar,
            search_field,
        ))
        .child(body);
    mtheme::panel_with_overlay(panel, editor_layers.pop().or(overflow_overlay))
}

fn build_selection_toolbar<S: 'static>(
    ui: &Panel,
    scoped: Scoped<S>,
    staged: ToolbarStaging,
    open_task: Option<OpenTask<S>>,
    on_reader_open: fn(&mut S, &mut Tx),
) -> (El, Option<El>) {
    let Some(selected_id) = ui.selected.clone() else {
        return (
            mtheme::idle_action_bar::<S>(
                t("missionsPanel.picker.actions"),
                t("missionsPanel.action.start"),
                t("missions.control.run.stop"),
                t("missionsPanel.overview"),
                t("missionsPanel.action.openConversation"),
                t("missionsPanel.picker.delete"),
                t("messageItem.actions.more"),
            ),
            None,
        );
    };
    // BA92: when a child task is selected, the single header toolbar hands off to that task
    // (mirrors `MissionTaskActions` in `packages/ui/src/components/mission-task-actions.tsx`):
    // Play/Stop/Delete/More stay in place disabled, Eye toggles the task reader, and Open
    // conversation targets the task's exact owned worker session (never falling back to coordinator).
    if let Some(selected_task) = ui
        .selected_task
        .as_ref()
        .filter(|st| st.mission_id == selected_id)
    {
        let task_mid = selected_task.mission_id.clone();
        let task_id = selected_task.task_id.clone();
        let task_key = selected_task.task_key.clone();
        let active_eye = ui.reader.is_task_open(&task_mid, &task_id);
        let eye_scoped = scoped.clone();
        let eye_btn = mtheme::toolbar_icon_button(
            &mtheme::EYE,
            t("missionsPanel.overview"),
            ActionTone::Neutral,
            false,
            false,
            Some(active_eye),
            move |state, tx| {
                if let Some(panel) = eye_scoped.get(state).0 {
                    let trigger = "mission-toolbar-overview";
                    if panel.toggle_task(&task_mid, &task_id, &task_key) {
                        panel
                            .reader
                            .set_return_focus(tx.focused().unwrap_or(trigger).to_owned());
                        on_reader_open(state, tx);
                        tx.focus("mission-reader-close", tx.focus_visible());
                    } else if let Some(back) = panel.reader.take_return_focus() {
                        tx.focus(back, tx.focus_visible());
                    }
                    tx.instant();
                }
            },
        )
        .checked(active_eye)
        .key("mission-toolbar-overview");

        let worker_session = ui
            .detail
            .snapshot
            .as_ref()
            .filter(|snap| snap.header.root.id == selected_id)
            .and_then(|snap| {
                let task = snap
                    .tasks
                    .find_by_id_or_key(&selected_task.task_id, &selected_task.task_key)?;
                let actors = ui.observation.current_actors();
                task_conversation_with_actors(
                    snap.header.root.coordinator_session_id(),
                    &actors,
                    task,
                )
            });
        let open_btn = if let (Some(open), Some(session_id)) = (open_task, worker_session) {
            mtheme::toolbar_icon_button(
                &mtheme::ARROW_UP_RIGHT,
                t("missionsPanel.task.openConversation"),
                ActionTone::Neutral,
                false,
                false,
                None,
                move |state, tx| {
                    open(state, session_id.clone(), tx);
                    tx.instant();
                },
            )
            .key("mission-toolbar-open-conversation")
        } else {
            mtheme::toolbar_icon_button(
                &mtheme::ARROW_UP_RIGHT,
                t("missionsPanel.task.openConversation"),
                ActionTone::Neutral,
                true,
                false,
                None,
                |_: &mut S, _: &mut Tx| {},
            )
            .key("mission-toolbar-open-conversation")
        };

        let bar = mtheme::selection_toolbar(t("missionsPanel.picker.actions"))
            .child(match staged.recovery {
                Some(recovery) => recovery_button::<S>(recovery),
                None => mtheme::toolbar_icon_button(
                    &mtheme::PLAY,
                    t("missionsPanel.action.start"),
                    ActionTone::Neutral,
                    true,
                    false,
                    None,
                    |_: &mut S, _: &mut Tx| {},
                )
                .key("mission-control-primary"),
            })
            .child(
                mtheme::toolbar_icon_button(
                    &mtheme::SQUARE,
                    t("missions.control.run.stop"),
                    ActionTone::Neutral,
                    true,
                    false,
                    None,
                    |_: &mut S, _: &mut Tx| {},
                )
                .key("mission-control-stop"),
            )
            .child(eye_btn)
            .child(open_btn)
            .child(
                mtheme::toolbar_icon_button(
                    &mtheme::TRASH,
                    t("missionsPanel.picker.delete"),
                    ActionTone::Danger,
                    true,
                    false,
                    None,
                    |_: &mut S, _: &mut Tx| {},
                )
                .key("mission-toolbar-delete"),
            )
            .child(
                mtheme::toolbar_icon_button(
                    &mtheme::MORE_HORIZONTAL,
                    t("messageItem.actions.more"),
                    ActionTone::Neutral,
                    true,
                    false,
                    None,
                    |_: &mut S, _: &mut Tx| {},
                )
                .key("mission-toolbar-more"),
            );
        return (bar, None);
    }
    let selected_summary = ui.summaries.iter().find(|row| row.id == selected_id);
    let selected_cal = ui
        .calendars
        .entries
        .iter()
        .find(|cal| cal.current_mission_id() == Some(selected_id.as_str()));
    let detail_state = ui
        .detail
        .snapshot
        .as_ref()
        .filter(|snapshot| snapshot.header.root.id == selected_id)
        .map(|snapshot| {
            (
                snapshot.header.root.status,
                snapshot.header.root.run_state,
                snapshot.header.root.revision,
            )
        });
    let summary_state = selected_summary.map(|row| (row.status, row.run_state, row.revision));
    let between = detail_state
        .filter(|(_, _, revision)| {
            summary_state.is_none_or(|(_, _, summary_revision)| *revision >= summary_revision)
        })
        .or(summary_state)
        .is_some_and(|(status, run_state, _)| {
            status != Status::Active || run_state == Some(RunState::Prepared)
        });
    let form_open = ui.one_time.is_open() || ui.calendars.editor.is_some();
    let cal_busy = ui.calendars.busy_mutation();

    // 1. Primary Play / Pause / Resume / Check button
    let checking = staged
        .primary
        .as_ref()
        .is_some_and(|action| action.primary_kind == Some(StagedPrimaryKind::Check));
    let primary_btn = if let Some(cal) = selected_cal
        && between
        && !checking
    {
        let cal_id = cal.id.clone();
        let paused = cal.paused;
        let glyph = if paused {
            &mtheme::PLAY
        } else {
            &mtheme::PAUSE
        };
        let label = format!(
            "{} · {}",
            t("missions.scheduling.title"),
            t(if paused {
                "missionsPanel.action.resume"
            } else {
                "missionsPanel.action.pause"
            })
        );
        let owner = scoped.clone();
        mtheme::toolbar_icon_button(
            glyph,
            &label,
            ActionTone::Neutral,
            form_open || cal_busy,
            true,
            None,
            move |state, tx| {
                if let Some(panel) = owner.get(state).0 {
                    panel.toggle_calendar_pause(&cal_id);
                    tx.instant();
                }
            },
        )
        .key("mission-control-primary")
    } else if let Some(recovery) = staged.recovery {
        recovery_button::<S>(recovery)
    } else if let Some(primary) = staged.primary {
        let press = primary.press;
        mtheme::toolbar_icon_button(
            primary.glyph,
            primary.label,
            ActionTone::Neutral,
            primary.disabled || form_open || (selected_cal.is_some() && cal_busy),
            primary.focusable_when_disabled,
            None,
            move |state: &mut S, tx| {
                if let Some(app_state) = (state as &mut dyn Any).downcast_mut::<crate::State>() {
                    press(app_state, tx);
                }
            },
        )
        .key("mission-control-primary")
    } else {
        let (glyph, label) = match selected_summary.map(|row| (row.status, row.run_state)) {
            Some((Status::Active, Some(RunState::Paused))) => {
                (&mtheme::PLAY, t("missionsPanel.action.resume"))
            }
            Some((Status::Active, Some(RunState::Running) | None)) => {
                (&mtheme::PAUSE, t("missionsPanel.action.pause"))
            }
            _ => (&mtheme::PLAY, t("missionsPanel.action.start")),
        };
        mtheme::toolbar_icon_button(
            glyph,
            label,
            ActionTone::Neutral,
            true,
            false,
            None,
            |_: &mut S, _: &mut Tx| {},
        )
        .key("mission-control-primary")
    };

    // 2. Stop button (Stop programming permanently when programmed & between, else Stop run)
    let stop_btn = if let Some(cal) = selected_cal
        && between
    {
        let cal_id = cal.id.clone();
        let owner = scoped.clone();
        mtheme::toolbar_icon_button(
            &mtheme::SQUARE,
            t("missions.scheduling.stop"),
            ActionTone::Neutral,
            form_open || cal_busy || checking,
            false,
            None,
            move |state, tx| {
                if let Some(panel) = owner.get(state).0 {
                    panel.request_calendar_delete(&cal_id);
                    tx.instant();
                }
            },
        )
        .key("mission-control-stop")
    } else if let Some(stop) = staged.stop {
        let press = stop.press;
        mtheme::toolbar_icon_button(
            stop.glyph,
            stop.label,
            ActionTone::Neutral,
            stop.disabled || form_open || (selected_cal.is_some() && cal_busy),
            stop.focusable_when_disabled,
            None,
            move |state: &mut S, tx| {
                if let Some(app_state) = (state as &mut dyn Any).downcast_mut::<crate::State>() {
                    press(app_state, tx);
                }
            },
        )
        .key("mission-control-stop")
    } else {
        mtheme::toolbar_icon_button(
            &mtheme::SQUARE,
            t("missions.control.run.stop"),
            ActionTone::Neutral,
            true,
            false,
            None,
            |_: &mut S, _: &mut Tx| {},
        )
        .key("mission-control-stop")
    };

    // 3. Summary / Overview reader toggle
    let active_eye = ui.reader.is_overview_open(&selected_id);
    let overview_id = selected_id.clone();
    let overview_scoped = scoped.clone();
    let overview_btn = mtheme::toolbar_icon_button(
        &mtheme::EYE,
        t("missionsPanel.overview"),
        ActionTone::Neutral,
        false,
        false,
        Some(active_eye),
        move |state, tx| {
            if let Some(panel) = overview_scoped.get(state).0 {
                let trigger = "mission-toolbar-overview";
                if panel.toggle_overview(&overview_id) {
                    panel
                        .reader
                        .set_return_focus(tx.focused().unwrap_or(trigger).to_owned());
                    on_reader_open(state, tx);
                    tx.focus("mission-reader-close", tx.focus_visible());
                } else if let Some(back) = panel.reader.take_return_focus() {
                    tx.focus(back, tx.focus_visible());
                }
                tx.instant();
            }
        },
    )
    .checked(active_eye)
    .key("mission-toolbar-overview");

    // 4. Open conversation (ArrowUpRight, matching Solid)
    let coord = selected_summary
        .map(|row| row.coordinator_session_id.clone())
        .filter(|id| !id.is_empty());
    let open_btn = if let (Some(open), Some(coord)) = (open_task, coord) {
        mtheme::toolbar_icon_button(
            &mtheme::ARROW_UP_RIGHT,
            t("missionsPanel.action.openConversation"),
            ActionTone::Neutral,
            false,
            false,
            None,
            move |state, tx| {
                open(state, coord.clone(), tx);
                tx.instant();
            },
        )
        .key("mission-toolbar-open-conversation")
    } else {
        mtheme::toolbar_icon_button(
            &mtheme::ARROW_UP_RIGHT,
            t("missionsPanel.action.openConversation"),
            ActionTone::Neutral,
            true,
            false,
            None,
            |_: &mut S, _: &mut Tx| {},
        )
        .key("mission-toolbar-open-conversation")
    };

    // 5. Delete (neutral grey at rest, danger red on hover)
    let delete_id = selected_id.clone();
    let delete_scoped = scoped.clone();
    let delete_btn = mtheme::toolbar_icon_button(
        &mtheme::TRASH,
        t("missionsPanel.picker.delete"),
        ActionTone::Danger,
        ui.one_time.busy || form_open || selected_cal.is_some() && (cal_busy || checking),
        false,
        None,
        move |state, tx| {
            if let Some(panel) = delete_scoped.get(state).0 {
                panel.open_delete_mission(&delete_id);
                tx.instant();
            }
        },
    )
    .key("mission-toolbar-delete");

    // 6. More actions (`…`) overflow menu trigger
    let more_open = ui.overflow_menu_open;
    let more_scoped = scoped.clone();
    let more_btn = mtheme::toolbar_icon_button(
        &mtheme::MORE_HORIZONTAL,
        t("messageItem.actions.more"),
        ActionTone::Neutral,
        false,
        false,
        Some(more_open),
        move |state, tx| {
            if let Some(panel) = more_scoped.get(state).0 {
                panel.overflow_menu_open = !panel.overflow_menu_open;
                tx.instant();
            }
        },
    )
    .expanded(more_open)
    .key("mission-toolbar-more");

    let bar = mtheme::selection_toolbar(t("missionsPanel.picker.actions"))
        .child(primary_btn)
        .child(stop_btn)
        .child(overview_btn)
        .child(open_btn)
        .child(delete_btn)
        .child(more_btn);

    let overlay = more_open.then(|| {
        let mut items = Vec::new();
        // Menu item 1: Request an update
        if let Some(req) = staged.request_update {
            let press = req.press;
            let owner = scoped.clone();
            items.push(mtheme::overflow_menu_item(
                "mission-menu-request",
                req.glyph,
                req.label,
                req.help,
                req.disabled,
                move |state: &mut S, tx| {
                    if let Some(panel) = owner.get(state).0 {
                        panel.overflow_menu_open = false;
                    }
                    if let Some(app_state) = (state as &mut dyn Any).downcast_mut::<crate::State>()
                    {
                        press(app_state, tx);
                    }
                },
            ));
        } else {
            items.push(mtheme::overflow_menu_item(
                "mission-menu-request",
                &mtheme::REFRESH_CW,
                t("missionsPanel.action.requestUpdate"),
                None,
                true,
                |_: &mut S, _: &mut Tx| {},
            ));
        }
        // Menu item 2: Interrupt now
        if let Some(interrupt) = staged.interrupt {
            let press = interrupt.press;
            let owner = scoped.clone();
            items.push(mtheme::overflow_menu_item(
                "mission-menu-interrupt",
                interrupt.glyph,
                interrupt.label,
                interrupt.help,
                interrupt.disabled,
                move |state: &mut S, tx| {
                    if let Some(panel) = owner.get(state).0 {
                        panel.overflow_menu_open = false;
                    }
                    if let Some(app_state) = (state as &mut dyn Any).downcast_mut::<crate::State>()
                    {
                        press(app_state, tx);
                    }
                },
            ));
        } else {
            items.push(mtheme::overflow_menu_item(
                "mission-menu-interrupt",
                &mtheme::PAUSE_CIRCLE,
                t("missionsPanel.action.interruptNow"),
                None,
                true,
                |_: &mut S, _: &mut Tx| {},
            ));
        }
        // Optional menu item: Refresh and resend unconfirmed control
        if let Some(replay) = staged.replay {
            let press = replay.press;
            let owner = scoped.clone();
            items.push(mtheme::overflow_menu_item(
                "mission-menu-replay",
                replay.glyph,
                replay.label,
                replay.help,
                replay.disabled,
                move |state: &mut S, tx| {
                    if let Some(panel) = owner.get(state).0 {
                        panel.overflow_menu_open = false;
                    }
                    if let Some(app_state) = (state as &mut dyn Any).downcast_mut::<crate::State>()
                    {
                        press(app_state, tx);
                    }
                },
            ));
        }
        // Menu item 3: Edit selected mission (calendar editor for programmed, one-time editor for active)
        let selected_active = selected_summary.is_some_and(|row| row.status == Status::Active);
        let edit_owner = scoped.clone();
        if let Some(cal) = selected_cal {
            let cal_id = cal.id.clone();
            items.push(mtheme::overflow_menu_item(
                "mission-menu-edit",
                &mtheme::PENCIL,
                t("missionsPanel.picker.edit"),
                None,
                ui.one_time.busy || form_open || cal_busy || checking,
                move |state, tx| {
                    if let Some(panel) = edit_owner.get(state).0 {
                        panel.open_calendar_editor(&cal_id);
                        tx.instant();
                    }
                },
            ));
        } else {
            let edit_id = selected_id.clone();
            items.push(mtheme::overflow_menu_item(
                "mission-menu-edit",
                &mtheme::PENCIL,
                t("missionsPanel.picker.edit"),
                None,
                ui.one_time.busy || form_open || !selected_active,
                move |state, tx| {
                    if let Some(panel) = edit_owner.get(state).0 {
                        panel.open_edit_mission(&edit_id);
                        tx.instant();
                    }
                },
            ));
        }
        let save_id = selected_id.clone();
        let save_owner = scoped.clone();
        items.push(mtheme::overflow_menu_item(
            "mission-menu-save-brief",
            &mtheme::BOOK_OPEN,
            t("missions.create.brief.saveAs"),
            None,
            form_open || ui.briefs.mode.is_some() || ui.recorded_brief(&save_id).is_none(),
            move |state, tx| {
                if let Some(panel) = save_owner.get(state).0 {
                    panel.save_selected_brief(&save_id);
                    super::briefs_view::focus_name(tx);
                    tx.instant();
                }
            },
        ));
        let dismiss_owner = scoped;
        mtheme::overflow_menu(
            "mission-toolbar-more",
            "missions-panel",
            t("messageItem.actions.more"),
            items,
            move |state, tx| {
                if let Some(panel) = dismiss_owner.get(state).0 {
                    panel.overflow_menu_open = false;
                    tx.instant();
                }
            },
        )
    });
    (bar, overlay)
}

fn recovery_button<S: 'static>(action: super::directory::StagedAction) -> El {
    let button = mtheme::toolbar_icon_button(
        action.glyph,
        action.label,
        ActionTone::Neutral,
        action.disabled,
        action.focusable_when_disabled,
        None,
        move |state: &mut S, tx| {
            if let Some(state) = (state as &mut dyn Any).downcast_mut::<crate::State>() {
                (action.press)(state, tx);
            }
        },
    )
    .key("mission-control-primary");
    match action.help {
        Some(help) => button.help(help).description(help),
        None => button,
    }
}

fn page_footer<S: 'static>(ui: &Panel, owner: Scoped<S>, kind: Kind) -> El {
    let mut footer = mtheme::column();
    if ui.busy(kind) && !(kind == Kind::Cleanups && ui.busy(Kind::Summaries)) {
        footer = footer.child(theme::note(t("missions.control.loading"), "status"));
    } else if ui.failed(kind) {
        footer = footer
            .child(mtheme::callout(
                t("missionsPanel.pages.failed"),
                CalloutTone::Danger,
                "alert",
            ))
            .child(layout::action_row().pad(Space::Sm).child(theme::button(
                t("missionsPanel.reader.retry"),
                Flat,
                false,
                move |s, tx| {
                    if let Some(panel) = owner.get(s).0 {
                        panel.more(kind);
                        tx.instant();
                    }
                },
            )));
    } else if ui.has_more(kind) {
        footer = footer.child(layout::action_row().pad(Space::Sm).child(theme::button(
            t("missionsPanel.pages.more"),
            Flat,
            false,
            move |s, tx| {
                if let Some(panel) = owner.get(s).0 {
                    panel.more(kind);
                    tx.instant();
                }
            },
        )));
    }
    footer
}

fn detail<S: 'static>(
    ui: &Panel,
    owner: Scoped<S>,
    actions: El,
    open_question: Option<OpenQuestion<S>>,
    on_reader_open: fn(&mut S, &mut Tx),
) -> El {
    let detail = &ui.detail;
    let mut result = mtheme::column()
        .key("mission-detail")
        .role("region")
        .label(t("missions.control.overview"));
    if let Some(selected_id) = ui.selected.as_deref()
        && let Some(calendar) = ui
            .calendars
            .entries
            .iter()
            .find(|cal| cal.current_mission_id() == Some(selected_id))
    {
        result = result.child(super::calendars::inline_detail(ui, calendar, owner.clone()));
    }
    if let Some(snapshot) = &detail.snapshot {
        let header = &snapshot.header.root;
        if !header.excerpt.is_empty() {
            result = result.description(&header.excerpt);
        }
        // BA57/BA92: Solid omits the scenario/playbook chip under every mission row, keeping
        // only live lifecycle callouts/unsettled controls when present.
        result = result.child(actions);
        if let Some(attention) = &snapshot.header.tasks.page.attention {
            let (remaining, exact) = snapshot.attention_remaining();
            let counts = &attention.counts;
            if remaining > 0 {
                let count = remaining.to_string();
                let label = if exact {
                    catalogue::format(
                        locale(),
                        if remaining == 1 {
                            "missionsPanel.tasks.attention.one"
                        } else {
                            "missionsPanel.tasks.attention.other"
                        },
                        &[("count", &count)],
                    )
                } else {
                    t("missionsPanel.tasks.attention.show").into()
                };
                let help = catalogue::format(
                    locale(),
                    "missionsPanel.tasks.attention.counts",
                    &[
                        ("blocked", &counts.blocked.to_string()),
                        ("failed", &counts.failed.to_string()),
                        ("recovery", &counts.recovery.to_string()),
                        ("notifications", &counts.notifications.to_string()),
                    ],
                );
                let attention_owner = owner.clone();
                result = result.child(
                    mtheme::action_bar().child(
                        theme::button(
                            &label,
                            Flat,
                            detail.busy() || detail.failed,
                            move |s, tx| {
                                if let Some(panel) = attention_owner.get(s).0 {
                                    panel.detail.attention();
                                    tx.instant();
                                }
                            },
                        )
                        .key("mission-attention-more")
                        .help(&help)
                        .description(help),
                    ),
                );
            }
        }
        let selected_task_id = ui
            .selected_task
            .as_ref()
            .filter(|st| st.mission_id == header.id)
            .map(|st| st.task_id.clone());
        let task_owner = owner.clone();
        let mission_id = header.id.clone();
        let mark_owner = owner.clone();
        let mark_mission = mission_id.clone();
        let marks = super::task_rows::TaskMarks {
            mission: mission_id.clone(),
            seen: ui.task_seen.clone(),
            acknowledge: Rc::new(move |s, task_id, task_key, tx| {
                if let Some(panel) = mark_owner.get(s).0 {
                    panel.acknowledge_task(&mark_mission, &task_id, &task_key);
                    tx.instant();
                }
            }),
        };
        let on_select: super::task_rows::TaskSelect<S> = Rc::new(
            move |s: &mut S, task_id: String, task_key: String, tx: &mut Tx| {
                if let Some(panel) = task_owner.get(s).0 {
                    let followed = panel.select_task(&mission_id, &task_id, &task_key);
                    let question = panel.selected_question();
                    if followed {
                        on_reader_open(s, tx);
                    }
                    if let (Some(open), Some(question)) = (&open_question, question) {
                        open(s, question, tx);
                    }
                    tx.instant();
                }
            },
        );
        result = result.child(snapshot.tasks.view_tasks::<S>(
            selected_task_id,
            Some(on_select),
            Some((
                snapshot.header.root.coordinator_session_id().to_owned(),
                ui.observation.actor_states(),
            )),
            Some(marks),
            Rc::new(ui.questions().by_task.into_keys().collect()),
        ));
    }
    if detail.busy() || detail.snapshot.is_none() && !detail.failed {
        result = result.child(theme::note(t("missions.control.loading"), "status"));
    } else if detail.failed {
        result = result
            .child(mtheme::callout(
                t("missionsPanel.pages.failed"),
                CalloutTone::Danger,
                "alert",
            ))
            .child(
                mtheme::action_bar().child(
                    theme::button(
                        t("missionsPanel.reader.retry"),
                        Flat,
                        false,
                        move |s, tx| {
                            if let Some(panel) = owner.get(s).0 {
                                panel.detail.retry();
                                tx.instant();
                            }
                        },
                    )
                    .key("mission-detail-retry"),
                ),
            );
    } else if detail
        .snapshot
        .as_ref()
        .is_some_and(|s| s.end < s.header.tasks.page.total)
    {
        result = result.child(
            mtheme::action_bar().child(
                theme::button(t("missionsPanel.pages.more"), Flat, false, move |s, tx| {
                    if let Some(panel) = owner.get(s).0 {
                        panel.detail.more();
                        tx.instant();
                    }
                })
                .key("mission-tasks-more"),
            ),
        );
    }
    result
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MissionMark {
    Permission,
    Interrupted,
    Working,
    Paused,
    Done,
    Prepared,
    Waiting,
    Idle,
}

fn mission_row_state<'a>(
    ui: &'a Panel,
    item: &Summary,
) -> (
    MissionMark,
    &'static str,
    StatusTone,
    &'static mtheme::Glyph,
    Option<&'a CalendarView>,
) {
    let activity = ui.row_activity(item);
    let question = if ui.selected.as_deref() == Some(item.id.as_str()) {
        ui.questions().mission.is_some()
            || !ui.observation.questions_complete() && ui.closed_row_question(&item.id).is_some()
    } else {
        ui.closed_row_question(&item.id).is_some()
    };
    let launch_mark = if question {
        MissionMark::Permission
    } else {
        let run = item.run_state.unwrap_or(RunState::Running);
        match item.status {
            Status::Failed => {
                if run == RunState::Running {
                    MissionMark::Interrupted
                } else {
                    MissionMark::Idle
                }
            }
            Status::Completed => {
                if ui.seen_completed.contains(&item.id) {
                    MissionMark::Idle
                } else {
                    MissionMark::Done
                }
            }
            Status::Stopped => MissionMark::Idle,
            Status::Active => match run {
                RunState::Paused => MissionMark::Paused,
                RunState::Prepared => MissionMark::Prepared,
                RunState::Stopped => MissionMark::Idle,
                RunState::Running => {
                    if activity.is_some_and(|a| a.has_working) {
                        MissionMark::Working
                    } else if activity.and_then(|a| a.coordinator_state)
                        == Some(ActorState::IdleWithoutReport)
                    {
                        MissionMark::Interrupted
                    } else {
                        MissionMark::Idle
                    }
                }
            },
        }
    };
    let programming = ui
        .calendars
        .entries
        .iter()
        .find(|cal| cal.current_mission_id() == Some(item.id.as_str()));
    let between = item.status != Status::Active || item.run_state == Some(RunState::Prepared);
    let mark = if let Some(cal) = programming {
        if !between || !matches!(launch_mark, MissionMark::Idle | MissionMark::Prepared) {
            launch_mark
        } else if cal.paused {
            MissionMark::Paused
        } else if cal_summary::next_due_millis(cal).is_some() {
            MissionMark::Waiting
        } else {
            launch_mark
        }
    } else {
        launch_mark
    };
    let state_text = if mark != launch_mark {
        t(if mark == MissionMark::Waiting {
            "missionsPanel.state.waiting"
        } else {
            "missions.scheduleList.state.paused"
        })
    } else if item.status == Status::Active
        && matches!(item.run_state, Some(RunState::Prepared | RunState::Paused))
    {
        t(match item.run_state {
            Some(RunState::Prepared) => "missions.control.run.prepared",
            _ => "missions.control.run.paused",
        })
    } else if item.status == Status::Active && mark == MissionMark::Interrupted {
        t("missionsPanel.state.interrupted")
    } else if item.status == Status::Active {
        t("missionsPanel.state.inProgress")
    } else {
        status(item.status, item.run_state)
    };
    let tone = match mark {
        MissionMark::Permission => StatusTone::Blocked,
        MissionMark::Interrupted | MissionMark::Paused => StatusTone::Paused,
        MissionMark::Working => StatusTone::Running,
        MissionMark::Done => StatusTone::Completed,
        MissionMark::Prepared | MissionMark::Waiting => StatusTone::Prepared,
        MissionMark::Idle => StatusTone::Idle,
    };
    let glyph = match mark {
        MissionMark::Paused => &mtheme::PAUSE,
        MissionMark::Waiting => &mtheme::HOURGLASS,
        MissionMark::Interrupted => &mtheme::ALERT_TRIANGLE,
        _ if programming.is_some() => &mtheme::REPEAT,
        _ => &mtheme::FLAG,
    };
    (mark, state_text, tone, glyph, programming)
}

/// Matches Solid `missionDisplayTitle` / `missionShortTitle`: an explicit title wins; otherwise
/// extract only the first line/sentence of the objective without trailing sentence punctuation.
pub(super) fn display_row_title(item: &Summary) -> std::borrow::Cow<'_, str> {
    if let Some(explicit) = item.title.as_deref() {
        let collapsed = collapse_whitespace(explicit);
        if !collapsed.is_empty() {
            return collapsed;
        }
    }
    short_objective_title(&item.objective)
}

fn collapse_whitespace(raw: &str) -> std::borrow::Cow<'_, str> {
    let trimmed = raw.trim();
    if !trimmed.contains(['\n', '\r', '\t']) && !trimmed.contains("  ") {
        return std::borrow::Cow::Borrowed(trimmed);
    }
    std::borrow::Cow::Owned(trimmed.split_whitespace().collect::<Vec<_>>().join(" "))
}

pub(super) fn short_objective_title(raw: &str) -> std::borrow::Cow<'_, str> {
    let trimmed = raw.trim();
    let mut end = trimmed.len();
    let mut chars = trimmed.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if ch == '\n' || ch == '\r' {
            end = idx;
            break;
        }
        if matches!(ch, '.' | '!' | '?' | '。' | '！' | '？') {
            match chars.peek() {
                None => {
                    end = idx;
                    break;
                }
                Some((_, next)) if next.is_whitespace() => {
                    end = idx;
                    break;
                }
                _ => {}
            }
        }
    }
    let head = trimmed[..end]
        .trim_end_matches(['.', '!', '?', '。', '！', '？'])
        .trim();
    collapse_whitespace(head)
}

fn row_description(row_status: &str, item: &Summary, programming: Option<&CalendarView>) -> String {
    let loc = locale();
    let mut parts = vec![row_status.to_owned()];
    if let Some(cal) = programming {
        if let Some(policy) = cal.launch_policy() {
            let criteria = cal_summary::describe_criteria(policy, loc).join("; ");
            if !criteria.is_empty() {
                parts.push(criteria);
            }
        }
        if cal.paused {
            let paused = t("missions.scheduleList.state.paused");
            if row_status != paused {
                parts.push(paused.to_owned());
            }
        } else {
            let zone = cal_summary::primary_zone(cal);
            let next_label = t(cal_summary::next_due_label_key(cal));
            let next_val = cal_summary::next_due_millis(cal)
                .map(|ms| cal_summary::format_epoch_ms(ms, loc, zone))
                .unwrap_or_else(|| t("missions.scheduleList.none").to_owned());
            parts.push(format!("{next_label} · {next_val}"));
        }
    }
    if item.updated_at > 0.0
        && item.updated_at.is_finite()
        && item.updated_at <= super::relative_time::MAX_EPOCH_MS as f64
    {
        let now_ms = crate::launcher::recent::now_epoch_ms();
        // Empty zone uses the host's local timezone at `updated_at` itself (historical DST),
        // matching Solid's `Intl.DateTimeFormat(locale, { dateStyle: "medium" })` without timeZone.
        let stamp =
            super::relative_time::mission_relative_time(item.updated_at as u64, now_ms, loc, "");
        if !stamp.is_empty() {
            parts.push(stamp);
        }
    }
    parts.join(" · ")
}

pub(super) fn mission_status_and_tone(
    ui: &Panel,
    id: &str,
    fallback_status: Status,
    fallback_run_state: Option<RunState>,
) -> (&'static str, StatusTone) {
    if let Some(item) = ui.summaries.iter().find(|row| row.id == id) {
        let (_, text, tone, _, _) = mission_row_state(ui, item);
        return (text, tone);
    }
    (
        status(fallback_status, fallback_run_state),
        status_tone(fallback_status, fallback_run_state),
    )
}

pub(super) fn status(status: Status, run_state: Option<RunState>) -> &'static str {
    t(match (status, run_state) {
        (Status::Completed, _) => "missions.control.status.completed",
        (Status::Failed, _) => "missions.control.status.failed",
        (Status::Stopped, _) => "missions.control.status.stopped",
        (Status::Active, Some(RunState::Prepared)) => "missions.control.run.prepared",
        (Status::Active, Some(RunState::Paused)) => "missions.control.run.paused",
        (Status::Active, Some(RunState::Stopped)) => "missions.control.status.stopped",
        (Status::Active, _) => "missionsPanel.state.inProgress",
    })
}

pub(super) fn status_tone(status: Status, run_state: Option<RunState>) -> StatusTone {
    match (status, run_state) {
        (Status::Completed, _) => StatusTone::Completed,
        (Status::Failed, _) => StatusTone::Failed,
        (Status::Stopped, _) | (Status::Active, Some(RunState::Stopped)) => StatusTone::Stopped,
        (Status::Active, Some(RunState::Prepared)) => StatusTone::Prepared,
        (Status::Active, Some(RunState::Paused)) => StatusTone::Paused,
        (Status::Active, _) => StatusTone::Running,
    }
}

pub(super) fn template_label(template: Template) -> &'static str {
    t(cal_summary::template_label_key(template))
}

#[cfg(test)]
mod batch2_tests {
    use super::*;

    #[test]
    fn short_objective_title_keeps_first_sentence_without_concatenating_body() {
        assert_eq!(
            short_objective_title(
                "Fiche 26 — Favoris et priorités dans la liste des sessions. Livrer et conserver pour essai deux implémentations."
            ),
            "Fiche 26 — Favoris et priorités dans la liste des sessions"
        );
        assert_eq!(
            short_objective_title("First line title\nSecond line details"),
            "First line title"
        );
        assert_eq!(
            short_objective_title("v1.2.3 release prep. Next step"),
            "v1.2.3 release prep"
        );
    }

    #[test]
    fn row_description_formats_updated_at_with_relative_time_and_medium_date() {
        let now_ms = crate::launcher::recent::now_epoch_ms();
        let make_summary = |updated_at: f64| Summary {
            id: "mis_1".into(),
            title: None,
            objective: "Check".into(),
            status: Status::Completed,
            run_state: None,
            coordinator_session_id: "ses_1".into(),
            actor_count: 1,
            updated_at,
            revision: 1,
            finish_sequence: None,
            task_count: Some(0),
        };
        let two_hours_ago = make_summary((now_ms.saturating_sub(2 * 3_600_000 + 10_000)) as f64);
        let en_recent = crate::strings::with_locale("en", || {
            row_description("Completed", &two_hours_ago, None)
        });
        assert_eq!(en_recent, "Completed · 2 hours ago");

        let two_days_ago = make_summary((now_ms.saturating_sub(2 * 86_400_000 + 10_000)) as f64);
        let fr_two_days =
            crate::strings::with_locale("fr", || row_description("Terminée", &two_days_ago, None));
        assert_eq!(fr_two_days, "Terminée · avant-hier");

        // 2020-01-15T12:00:00Z is always >= 7 days from now and must render medium date without time.
        let older = make_summary(1_579_089_600_000.0);
        let en_old =
            crate::strings::with_locale("en", || row_description("Completed", &older, None));
        assert!(
            en_old.starts_with("Completed · Jan ")
                && en_old.ends_with(", 2020")
                && !en_old.contains(':'),
            "expected medium date-only without time, got {en_old:?}"
        );

        let out_of_range = make_summary(1.0e20);
        assert_eq!(
            crate::strings::with_locale("en", || row_description("Completed", &out_of_range, None)),
            "Completed"
        );
    }
}
