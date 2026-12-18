//! Combobox and listbox `select` action orchestration for live Rune automation.
use super::super::{
    AutomationBridge, PointerAction, keys,
    snapshot::{RefTarget, normalize},
};
use super::{
    FOCUS_SETTLE_TIMEOUT, action_error,
    keyboard::{focus_ref, send_keys},
    require_ref, snapshot_error,
};
use rune::{Key, KeyEvent, Mods};
use serde_json::{Value, json};
use std::time::Instant;

pub(super) fn run_select(
    bridge: &AutomationBridge,
    command: &serde_json::Map<String, Value>,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Value {
    let Some(ref_id) = command
        .get("ref")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())
    else {
        return action_error("select requires ref: a ref from the latest inspection");
    };
    let values = command
        .get("values")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if values.is_empty() {
        return action_error(
            "select requires ref and values: the option labels or values to choose",
        );
    }

    let _demand = bridge.hold_inspect_demand();
    let target = match require_ref(bridge, ref_id, expires, cancelled) {
        Ok(target) => target,
        Err(err) => return err,
    };
    if target.disabled {
        return action_error(&format!("{ref_id} is disabled"));
    }
    if target.role == "option" {
        return action_error(&format!(
            "{ref_id} is an option; click it directly or call select on its combobox/listbox"
        ));
    }
    if !matches!(target.role.as_str(), "combobox" | "listbox") {
        return action_error(&format!(
            "{ref_id} is not a select or combobox; click it to open its menu, then click the option"
        ));
    }

    let driver = bridge.live_driver();
    let mut opened_by_us = false;
    if target.role == "combobox" && target.expanded != Some(true) {
        if let Err(message) = driver.inject_pointer(
            &PointerAction::Click {
                target: target.clone(),
                right_button: false,
            },
            expires,
            cancelled,
        ) {
            return action_error(&message);
        }
        opened_by_us = true;
        match driver.resolve_popup(&values, false, expires, cancelled) {
            Ok(Some(selected)) => return json!({ "selected": selected }),
            Ok(None) => {}
            Err(message) => return action_error(&message),
        }
    }

    let dismiss_if_opened = |opened: bool| {
        if opened {
            let _ = send_keys(
                bridge,
                vec![KeyEvent {
                    key: Key::Escape,
                    mods: Mods::default(),
                }],
                expires,
                cancelled,
            );
        }
    };

    let tree = match bridge.ensure_fresh_tree(expires, cancelled) {
        Ok(tree) => tree,
        Err(err) => {
            dismiss_if_opened(opened_by_us);
            return snapshot_error(err);
        }
    };
    let Some(listbox) = tree.find_select_listbox(&target) else {
        dismiss_if_opened(opened_by_us);
        return action_error(&format!(
            "{ref_id} did not open a selectable list of options"
        ));
    };

    let is_multiselect = listbox
        .states
        .iter()
        .any(|state| state == "multiselectable");
    if values.len() > 1 && !is_multiselect {
        dismiss_if_opened(opened_by_us);
        return action_error("Select does not support choosing multiple options");
    }

    let mut options = Vec::new();
    listbox.collect_options(&mut options);
    if options.is_empty() {
        dismiss_if_opened(opened_by_us);
        return action_error(&format!("{ref_id} has no selectable options"));
    }

    let mut planned = Vec::with_capacity(values.len());
    for wanted in &values {
        let matched = find_matching_option(&options, wanted);
        let Some(option) = matched else {
            dismiss_if_opened(opened_by_us);
            return action_error(&rune_theme_codenomad::automation::missing_option_error(
                wanted,
                ref_id,
                options
                    .iter()
                    .map(|option| (option.name.as_str(), option.value.as_str(), option.disabled)),
            ));
        };
        if option.disabled {
            dismiss_if_opened(opened_by_us);
            return action_error(&format!(
                "Option {} is disabled",
                Value::from(option.name.as_str())
            ));
        }
        if !planned.contains(&option) {
            planned.push(option);
        }
    }

    let mut chosen = Vec::with_capacity(planned.len());
    for (index, &planned_option) in planned.iter().enumerate() {
        let mut option = planned_option.clone();
        // Scroll option into view inside a long listbox if it has a unique key and sits outside
        // the listbox bounds.
        if let (Some(opt_key), Some(opt_bounds), Some(list_bounds)) = (
            option.key.clone().filter(|_| !option.key_ambiguous),
            option.bounds,
            listbox.bounds,
        ) {
            let outside_list = opt_bounds[1] < list_bounds[1]
                || opt_bounds[1] + opt_bounds[3] > list_bounds[1] + list_bounds[3];
            if outside_list {
                if let Ok(gen_at_apply) = bridge.dispatch_tx(
                    move |tx| {
                        tx.scroll_into_view(opt_key);
                        true
                    },
                    expires,
                    cancelled,
                ) {
                    let settle_deadline = (Instant::now() + FOCUS_SETTLE_TIMEOUT).min(expires);
                    let _ = bridge.wait_for_frame_change(
                        gen_at_apply,
                        settle_deadline.saturating_duration_since(Instant::now()),
                        cancelled,
                    );
                }
                if let Ok(refreshed) = bridge.ensure_fresh_tree(expires, cancelled)
                    && let Some(fresh_opt) =
                        refreshed.resolve_ref_target(&option.ref_id, &option.identity)
                {
                    option = fresh_opt;
                }
            }
        }
        let label = if !option.name.is_empty() {
            option.name.clone()
        } else {
            option.value.clone()
        };
        // A plain activation replaces the selection. Add subsequent options with
        // the listbox's primary-modifier keyboard gesture, even for disjoint rows.
        if index > 0 {
            let add = KeyEvent {
                key: Key::Enter,
                mods: keys::primary_mods(),
            };
            if let Err(err) = focus_ref(bridge, &option, true, expires, cancelled)
                .and_then(|()| send_keys(bridge, vec![add], expires, cancelled))
            {
                dismiss_if_opened(opened_by_us);
                return err;
            }
        } else if let Err(message) = driver.inject_pointer(
            &PointerAction::Click {
                target: option,
                right_button: false,
            },
            expires,
            cancelled,
        ) {
            dismiss_if_opened(opened_by_us);
            return action_error(&message);
        }
        chosen.push(label);
    }

    if is_multiselect {
        let current = match bridge.ensure_fresh_tree(expires, cancelled) {
            Ok(tree) => tree,
            Err(err) => return snapshot_error(err),
        };
        for option in &options {
            let confirmed = current
                .root
                .find_by_identity(&option.identity)
                .is_some_and(|node| {
                    node.states
                        .iter()
                        .any(|state| matches!(state.as_str(), "selected" | "checked"))
                        == planned.contains(&option)
                });
            if !confirmed {
                return action_error("Selection could not be confirmed; inspect again");
            }
        }
    }

    json!({ "selected": chosen })
}

fn find_matching_option<'a>(options: &'a [RefTarget], wanted: &str) -> Option<&'a RefTarget> {
    if let Some(exact) = options
        .iter()
        .find(|opt| opt.name == wanted || (!opt.value.is_empty() && opt.value == wanted))
    {
        return Some(exact);
    }
    let needle = normalize(wanted);
    options.iter().find(|opt| {
        normalize(&opt.name) == needle || (!opt.value.is_empty() && normalize(&opt.value) == needle)
    })
}
