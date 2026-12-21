mod blank_options_and_kinds;
mod bounded_patterns_and_parity;
mod budget_and_limits;
mod close_guard_and_cascades;
mod controls_and_identity;
mod custom_defaults_and_dedup;
mod custom_order_and_caching;
mod hidden_provenance_and_limits;
mod preserved_multiselect_and_rejection;
mod reconciliation_and_promotion;
mod retry_and_attribution;
mod revealed_a11y_and_deferred;
mod round28_utf8_and_async_reject;
mod round29_paste_and_stale_reject;
mod round30_and_round31;
mod round32_and_form_input;
mod round9_regressions;
mod tab_order_and_bounds;

use super::form_view::{actions, fields};
use crate::{State, agent_api::Form, agent_forms};
use rune::{Cx, El, Key, KeyEvent, Mods, Runtime, col};
use rune_theme_codenomad::layout::{self, Layout};

fn state_with_form(form: Form) -> (State, codenomad_client::Receiver<crate::agent::PendingJob>) {
    let (jobs, _) = codenomad_client::bounded(1);
    let (stop, _) = codenomad_client::bounded(1);
    let (_, results) = codenomad_client::bounded(1);
    let (forms_tx, forms_rx) = codenomad_client::bounded(4);
    let mut handle = crate::agent::Handle::test(jobs, stop, results);
    handle.forms = forms_tx;
    let mut ui = crate::agent::Ui::new(handle);
    ui.reading = false;
    ui.known = true;
    ui.mark_pending_known();
    ui.forms_lane.reading = false;
    ui.online = true;
    while forms_rx.try_recv().is_ok() {}
    ui.selected = form.id.clone();
    ui.forms.push(form);
    agent_forms::seed(&ui.forms, &mut ui.drafts);
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    s.agent = Some(ui);
    (s, forms_rx)
}

fn render_form(s: &State, cx: &mut Cx<State>) -> El {
    layout::render(cx, |_| {
        let Some(a) = s.agent.as_ref() else {
            return col();
        };
        let Some(form) = a.forms.first() else {
            return col();
        };
        let scope = s.input_scope.clone();
        col()
            .full_width()
            .full_height()
            .child(fields(s, form))
            .child(actions(s, form))
            .children(a.question_presentation_epoch().map(|epoch| {
                layout::layout_probe(format!("question-arrival-{epoch}")).on_mount(
                    move |s: &mut State, tx| {
                        tx.live_only();
                        if s.current_scope(&scope)
                            && let Some(a) = s.agent.as_ref()
                        {
                            a.stamp_question_arrival(epoch, tx.clock());
                        }
                    },
                )
            }))
    })
}

fn find_node<'a>(
    tree: &'a rune::rune_json::Value,
    key: &str,
) -> Option<&'a rune::rune_json::Value> {
    if tree["key"] == key {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|child| find_node(child, key))
}

fn find_input<'a>(
    tree: &'a rune::rune_json::Value,
    wrapper_key: &str,
) -> &'a rune::rune_json::Value {
    let wrapper = find_node(tree, wrapper_key)
        .unwrap_or_else(|| panic!("missing textarea wrapper {wrapper_key}"));
    find_node(wrapper, "input")
        .unwrap_or_else(|| panic!("missing inner input inside {wrapper_key}: {wrapper}"))
}

fn has_state(node: &rune::rune_json::Value, state: &str) -> bool {
    node["states"]
        .as_array()
        .is_some_and(|states| states.iter().any(|s| s == state))
}

fn collect_names(tree: &rune::rune_json::Value, out: &mut Vec<String>) {
    if let Some(name) = tree["name"].as_str() {
        out.push(name.to_string());
    }
    if let Some(children) = tree["children"].as_array() {
        for child in children {
            collect_names(child, out);
        }
    }
}

fn collect_values(tree: &rune::rune_json::Value, out: &mut Vec<String>) {
    if let Some(value) = tree["value"].as_str()
        && !value.is_empty()
    {
        out.push(value.to_string());
    }
    if let Some(children) = tree["children"].as_array() {
        for child in children {
            collect_values(child, out);
        }
    }
}

fn focused_key(rt: &mut Runtime<State>) -> Option<String> {
    let mut key = None;
    rt.update(|_, tx| key = tx.focused().map(str::to_owned));
    key
}

fn tap(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("missing form control {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

fn press_key(rt: &mut Runtime<State>, key: Key) {
    let event = KeyEvent {
        key,
        mods: Mods::default(),
    };
    rt.key(event.clone());
    rt.key_up(event);
    rt.frame(1.0 / 60.0);
}
