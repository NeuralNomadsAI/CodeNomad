use super::Scoped;
use crate::{
    missions::{
        directory::{Panel, StagedAction, StagedPrimaryKind, ToolbarStaging},
        task_rows::{OpenTask, task_conversation_with_actors},
    },
    strings::t,
};
use codenomad_client::missions::{RunState, Status};
use rune::{El, Tx};
use rune_theme_codenomad::{
    action_menu::{self, SurfaceOptions},
    missions::{self as mtheme, ActionTone},
};
use std::{any::Any, rc::Rc};

const MENU_TRIGGER: &str = "mission-toolbar-more";
const MENU_SURFACE: &str = "mission-toolbar-more-menu";

fn mission_menu_item<S: 'static>(
    key: &'static str,
    glyph: &'static mtheme::Glyph,
    label: &str,
    help: Option<&str>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> action_menu::Item<S> {
    let mut item = action_menu::Item::new(key, label, press);
    item.icon = Some(Rc::new(move || action_menu::item_icon(glyph)));
    item.description = help.map(Into::into);
    item.disabled = disabled;
    item
}

pub(super) fn build_selection_toolbar<S: 'static>(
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
    // When a child task is selected, the single header toolbar hands off to that task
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
                mtheme::toolbar_menu_trigger(t("messageItem.actions.more"))
                    .disabled(true)
                    .build(false, Some(MENU_SURFACE))
                    .key(MENU_TRIGGER),
            );
        return (bar, None);
    }
    let selected_summary = ui.summaries.iter().find(|row| row.id == selected_id);
    let selected_cal = ui
        .calendars
        .entries
        .iter()
        .find(|cal| cal.current_mission_id() == Some(selected_id.as_str()));
    let detail_root = ui
        .detail
        .snapshot
        .as_ref()
        .filter(|snapshot| snapshot.header.root.id == selected_id)
        .map(|snapshot| &snapshot.header.root);
    let detail_state = detail_root.map(|root| (root.status, root.run_state, root.revision));
    let summary_state = selected_summary.map(|row| (row.status, row.run_state, row.revision));
    let latest_state = detail_state
        .filter(|(_, _, revision)| {
            summary_state.is_none_or(|(_, _, summary_revision)| *revision >= summary_revision)
        })
        .or(summary_state);
    let between = latest_state.is_some_and(|(status, run_state, _)| {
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
    .key("mission-toolbar-overview");

    // 4. Open conversation (ArrowUpRight, matching Solid)
    let detail_coord = detail_root
        .map(|root| root.coordinator_session_id())
        .filter(|id| !id.is_empty());
    let summary_coord = selected_summary
        .map(|row| row.coordinator_session_id.as_str())
        .filter(|id| !id.is_empty());
    let coord = detail_coord
        .filter(|_| {
            detail_state.is_some_and(|(_, _, revision)| {
                summary_state.is_none_or(|(_, _, summary_revision)| revision >= summary_revision)
            })
        })
        .or(summary_coord)
        .or(detail_coord)
        .map(str::to_owned);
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
    let more_btn = action_menu::trigger_view(
        mtheme::toolbar_menu_trigger(t("messageItem.actions.more")),
        more_open,
        MENU_TRIGGER,
        MENU_SURFACE,
        Some("mission-menu-request".into()),
        Some("mission-menu-save-brief".into()),
        move |state, toggle, tx| {
            if let Some(panel) = more_scoped.get(state).0 {
                panel.overflow_menu_open = if toggle {
                    !panel.overflow_menu_open
                } else {
                    true
                };
                tx.instant();
                panel.overflow_menu_open
            } else {
                false
            }
        },
    );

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
            items.push(mission_menu_item(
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
            items.push(mission_menu_item(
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
            items.push(mission_menu_item(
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
            items.push(mission_menu_item(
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
            items.push(mission_menu_item(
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
        let selected_active = latest_state.is_some_and(|(status, _, _)| status == Status::Active);
        let edit_owner = scoped.clone();
        if let Some(cal) = selected_cal {
            let cal_id = cal.id.clone();
            items.push(mission_menu_item(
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
            items.push(mission_menu_item(
                "mission-menu-edit",
                &mtheme::PENCIL,
                t("missionsPanel.picker.edit"),
                None,
                ui.one_time.busy || form_open || !selected_active || detail_root.is_none(),
                move |state, tx| {
                    if let Some(panel) = edit_owner.get(state).0 {
                        panel.open_edit_mission(&edit_id);
                        tx.instant();
                    }
                },
            ));
        }
        let sub_id = selected_id.clone();
        let sub_owner = scoped.clone();
        items.push(mission_menu_item(
            "mission-menu-new-sub-mission",
            &mtheme::PLUS,
            t("missions.action.newSubMission"),
            None,
            ui.one_time.busy || form_open || ui.briefs.mode.is_some(),
            move |state, tx| {
                if let Some(panel) = sub_owner.get(state).0 {
                    panel.open_create_sub_mission(&sub_id);
                    tx.instant();
                }
            },
        ));
        let save_id = selected_id.clone();
        let save_owner = scoped.clone();
        items.push(mission_menu_item(
            "mission-menu-save-brief",
            &mtheme::BOOK_OPEN,
            t("missions.create.brief.saveAs"),
            None,
            form_open || ui.briefs.mode.is_some() || ui.recorded_brief(&save_id).is_none(),
            move |state, tx| {
                if let Some(panel) = save_owner.get(state).0 {
                    panel.save_selected_brief(&save_id);
                    crate::missions::briefs_view::focus_name(tx);
                    tx.instant();
                }
            },
        ));
        let dismiss_owner = scoped;
        action_menu::surface(
            MENU_SURFACE.into(),
            t("messageItem.actions.more"),
            MENU_TRIGGER,
            SurfaceOptions {
                bounds: Some("missions-panel"),
                min_width: Some(action_menu::COMPACT_OVERLAY_MIN_WIDTH),
                ..Default::default()
            },
            action_menu::controlled_rows(items, true),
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

fn recovery_button<S: 'static>(action: StagedAction) -> El {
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
