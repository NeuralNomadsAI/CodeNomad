use super::{
    DropTarget, GestureStep, LiveCommand, LiveJob, LiveOutcome, LivePointerAction,
    hit_test::{
        element_name, find_live_element, live_key_matches, resolve_point,
        resolve_visible_unoccluded_point, resolve_wheel_point,
    },
    popup::{PopupMatch, collect_popup_items, find_popup_item, missing_option_error},
};
use rune::Runtime;
use std::collections::VecDeque;

const DRAG_STEPS: usize = 6;

pub(super) fn release_pressed_pointer<S: 'static>(rt: &mut Runtime<S>, job: &mut LiveJob) {
    if job.pressed.take().is_some() {
        // Use Rune's built-in pointer cancel so neither a click (`on_press`) nor a mid-drag
        // drop commits when a gesture is cancelled or times out.
        rt.cancel_pointer();
    }
    job.steps.clear();
}

/// Advance one step of `job` against any live `rune::Runtime<S>` (headless test mode, where
/// no native OS popup menu presenter owns `rt.popup_menu()`).
pub fn advance_live_job<S: 'static>(
    rt: &mut Runtime<S>,
    job: &mut LiveJob,
) -> Result<Option<LiveOutcome>, String> {
    advance_live_job_with_mode(rt, job, true)
}

/// Advance one step of `job` against `rt`. When `allow_headless_popup` is `false` (all live
/// desktop compositor windows), an open `rt.popup_menu()` is refused instead of calling
/// `rt.resolve_popup`, preventing desynchronization with native OS or fallback popup presenters.
pub fn advance_live_job_with_mode<S: 'static>(
    rt: &mut Runtime<S>,
    job: &mut LiveJob,
    allow_headless_popup: bool,
) -> Result<Option<LiveOutcome>, String> {
    if job.is_cancelled() {
        release_pressed_pointer(rt, job);
        return Ok(Some(LiveOutcome::Done));
    }

    if !job.started {
        job.started = true;
        match &job.command {
            LiveCommand::ResolvePopup {
                wanted,
                dismiss_on_miss,
            } => {
                let Some(menu) = rt.popup_menu() else {
                    return Ok(Some(LiveOutcome::PopupResolved(None)));
                };
                if !allow_headless_popup {
                    return Err(
                        "Select cannot drive a host popup menu; use an in-window select listbox instead"
                            .to_owned(),
                    );
                }
                if wanted.len() > 1 {
                    if *dismiss_on_miss {
                        let _ = rt.resolve_popup(None);
                    }
                    return Err("Select does not support choosing multiple options".to_owned());
                }
                let target_label = wanted
                    .first()
                    .ok_or_else(|| "select requires values".to_owned())?;
                match find_popup_item(menu, target_label) {
                    PopupMatch::Found {
                        id,
                        title,
                        enabled: true,
                    } => {
                        rt.resolve_popup(Some(&id))
                            .map_err(|err| format!("Failed to select popup option: {err:?}"))?;
                        job.resolved_popup = Some(vec![title]);
                        job.steps.push_back(GestureStep::Settle);
                        return Ok(None);
                    }
                    PopupMatch::Found {
                        title,
                        enabled: false,
                        ..
                    } => {
                        if *dismiss_on_miss {
                            let _ = rt.resolve_popup(None);
                        }
                        return Err(format!(
                            "Option {} is disabled",
                            serde_json::Value::from(title)
                        ));
                    }
                    PopupMatch::Missing => {
                        let mut items = Vec::new();
                        collect_popup_items(menu, &mut items);
                        let message = missing_option_error(
                            target_label,
                            "menu",
                            items
                                .iter()
                                .map(|item| (item.title(), item.id(), !item.is_enabled())),
                        );
                        if *dismiss_on_miss {
                            let _ = rt.resolve_popup(None);
                        }
                        return Err(message);
                    }
                }
            }
            LiveCommand::Pointer(action) => {
                plan_pointer_steps(rt, action, &mut job.steps)?;
                if let LivePointerAction::Drag { to, .. } = action {
                    let elements = rt.elements();
                    let target = find_live_element(&elements, to).ok_or_else(|| {
                        format!("{} has no live drop target; inspect again", to.ref_id)
                    })?;
                    if !live_key_matches(&elements, target, to) {
                        return Err(format!(
                            "{} has no live drop target; inspect again",
                            to.ref_id
                        ));
                    }
                    // An anonymous path identifies a slot, not an element, across a view commit.
                    let anonymous = if to.key.is_none() || to.key_ambiguous {
                        let name = element_name(target).filter(|name| {
                            !name.is_empty()
                                && elements
                                    .iter()
                                    .filter(|el| {
                                        !el.exiting
                                            && el.key == to.key
                                            && el.role == target.role
                                            && element_name(el) == Some(*name)
                                    })
                                    .take(2)
                                    .count()
                                    == 1
                        });
                        Some((rt.stats.commits, name.map(str::to_owned)))
                    } else {
                        None
                    };
                    job.drop_target = Some(DropTarget {
                        path: target.path.clone(),
                        role: target.role,
                        anonymous,
                    });
                }
            }
            LiveCommand::Keys(keys) => {
                rt.update_if(|_, tx| {
                    for key in keys {
                        tx.send_key(key.clone());
                    }
                    false
                });
                job.steps.push_back(GestureStep::Settle);
                return Ok(None);
            }
            LiveCommand::Wheel {
                target,
                fallback_point,
                dx,
                dy,
            } => {
                let (x, y) = resolve_wheel_point(rt, target.as_ref(), *fallback_point)?;
                job.steps.push_back(GestureStep::Wheel {
                    x,
                    y,
                    dx: *dx,
                    dy: *dy,
                });
                job.steps.push_back(GestureStep::Settle);
            }
        }
    }

    let Some(step) = job.steps.pop_front() else {
        return Ok(Some(LiveOutcome::Done));
    };

    match step {
        GestureStep::Move { x, y } => {
            rt.pointer_move(x, y);
            if let Some((right_button, _, _)) = job.pressed {
                job.pressed = Some((right_button, x, y));
            }
        }
        GestureStep::PrimaryDown { x, y } => {
            rt.pointer_move(x, y);
            rt.pointer_down(x, y);
            job.pressed = Some((false, x, y));
        }
        GestureStep::PrimaryUp { x, y } => {
            rt.pointer_up(x, y);
            job.pressed = None;
        }
        GestureStep::SecondaryDown { x, y } => {
            rt.pointer_move(x, y);
            rt.secondary_down(x, y);
            job.pressed = Some((true, x, y));
        }
        GestureStep::SecondaryUp { x, y } => {
            rt.secondary_up(x, y);
            job.pressed = None;
        }
        GestureStep::AimAtDrop | GestureStep::Drop => {
            let LiveCommand::Pointer(LivePointerAction::Drag { to, .. }) = &job.command else {
                unreachable!("only a drag gesture plans a drop")
            };
            let point = job
                .drop_target
                .as_ref()
                .ok_or_else(|| format!("{} is no longer in the page; inspect again", to.ref_id))
                .and_then(|target| resolve_point(rt, to, "drop", Some(target)));
            let (x, y) = match point {
                Ok(point) => point,
                Err(error) => {
                    release_pressed_pointer(rt, job);
                    return Err(error);
                }
            };
            rt.pointer_move(x, y);
            if matches!(step, GestureStep::Drop) {
                rt.pointer_up(x, y);
                job.pressed = None;
            }
        }
        GestureStep::Wheel { x, y, dx, dy } => {
            rt.pointer_move(x, y);
            rt.wheel_began();
            rt.wheel_xy(x, y, dx, dy);
            rt.wheel_ended();
        }
        GestureStep::Settle => {
            // One full post-input frame has already stepped and painted before this step runs.
            return Ok(Some(match job.resolved_popup.take() {
                Some(selected) => LiveOutcome::PopupResolved(Some(selected)),
                None => LiveOutcome::Done,
            }));
        }
    }

    if job.steps.is_empty() {
        Ok(Some(LiveOutcome::Done))
    } else {
        Ok(None)
    }
}

pub(super) fn plan_pointer_steps<S: 'static>(
    rt: &Runtime<S>,
    action: &LivePointerAction,
    steps: &mut VecDeque<GestureStep>,
) -> Result<(), String> {
    let source = match action {
        LivePointerAction::Click { target, .. } => Some(target),
        LivePointerAction::Drag { from, .. } => Some(from),
        LivePointerAction::Hover { .. } => None,
    };
    if source.is_some_and(|target| {
        matches!(
            target.key.as_deref(),
            Some("rune-caption-minimize" | "rune-caption-maximize" | "rune-caption-close")
        )
    }) {
        return Err("Automation cannot change window state through the native caption".into());
    }
    match action {
        LivePointerAction::Click {
            target,
            right_button,
        } => {
            if target.disabled {
                return Err(format!("{} is disabled", target.ref_id));
            }
            let (x, y) = resolve_visible_unoccluded_point(rt, target, "click")?;
            if *right_button {
                steps.push_back(GestureStep::SecondaryDown { x, y });
                steps.push_back(GestureStep::SecondaryUp { x, y });
            } else {
                steps.push_back(GestureStep::PrimaryDown { x, y });
                steps.push_back(GestureStep::PrimaryUp { x, y });
            }
            steps.push_back(GestureStep::Settle);
            Ok(())
        }
        LivePointerAction::Hover { target } => {
            let (x, y) = resolve_visible_unoccluded_point(rt, target, "hover")?;
            steps.push_back(GestureStep::Move { x, y });
            steps.push_back(GestureStep::Settle);
            Ok(())
        }
        LivePointerAction::Drag { from, to } => {
            if from.disabled {
                return Err(format!("{} is disabled", from.ref_id));
            }
            let (fx, fy) = resolve_visible_unoccluded_point(rt, from, "drag from")?;
            let (tx, ty) = resolve_visible_unoccluded_point(rt, to, "drag to")?;
            steps.push_back(GestureStep::PrimaryDown { x: fx, y: fy });
            for step in 1..DRAG_STEPS {
                let frac = step as f32 / DRAG_STEPS as f32;
                steps.push_back(GestureStep::Move {
                    x: fx + (tx - fx) * frac,
                    y: fy + (ty - fy) * frac,
                });
            }
            steps.push_back(GestureStep::AimAtDrop);
            steps.push_back(GestureStep::Drop);
            steps.push_back(GestureStep::Settle);
            Ok(())
        }
    }
}
