use super::*;
use crate::{
    State,
    agent_api::{Form, FormOwner, Permission},
};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, edit::TextEdit};
use serde_json::json;

fn view_en(s: &State, cx: &mut Cx<State>) -> El {
    crate::strings::with_locale("en", || crate::view(s, cx))
}

fn view_he(s: &State, cx: &mut Cx<State>) -> El {
    crate::strings::with_locale("he", || crate::view(s, cx))
}

fn permission(id: &str, supported: bool) -> Permission {
    Permission {
        id: id.into(),
        session_id: String::new(),
        action: "bash".into(),
        resources: vec!["cargo test".into()],
        message: "Run tests".into(),
        supported,
        save: vec!["*".into()],
        can_save: true,
        tool: None,
        diff: None,
        detail: None,
        review_v2: false,
    }
}

fn with_diff(id: &str, text: &str) -> Permission {
    let mut request = permission(id, true);
    request.diff = Some(crate::agent_api::PermissionDiff::Source {
        text: text.into(),
        path: Some("src/main.rs".into()),
    });
    request
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
}

fn form(id: &str) -> Form {
    Form {
        id: id.into(),
        title: "Confirm target".into(),
        fields: vec![json!({
            "key": "note",
            "type": "string",
            "title": "Note",
            "required": true
        })],
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: FormOwner::default(),
    }
}

fn runtime_with_channels(
    setup: impl FnOnce(&mut Ui),
    view_fn: fn(&State, &mut Cx<State>) -> El,
) -> (Runtime<State>, Receiver<PendingJob>, Receiver<PendingJob>) {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    let (jobs, _jobs_rx) = bounded(4);
    let (permissions, perm_rx) = bounded(4);
    let (forms, form_rx) = bounded(4);
    let (catalog, _cat_rx) = bounded(4);
    let (stop, _stop_rx) = bounded(4);
    let (_results_tx, results) = bounded(4);
    let mut ui = Ui::new(Handle {
        connection: None,
        workspace_id: None,
        session_id: String::new(),
        jobs,
        permissions,
        permission_mutations: None,
        form_mutations: None,
        session_forms: None,
        forms,
        catalog,
        stop,
        results,
    });
    ui.online = true;
    ui.known = true;
    ui.permissions_lane.known = true;
    ui.permissions_lane.reading = false;
    ui.forms_lane.known = true;
    ui.forms_lane.reading = false;
    while perm_rx.try_recv().is_ok() {}
    while form_rx.try_recv().is_ok() {}
    setup(&mut ui);
    s.agent = Some(ui);
    let mut rt = Runtime::new(s, view_fn, (1000.0, 900.0), Env::new(false, 1.0));
    for _ in 0..8 {
        rt.frame(0.02);
    }
    (rt, perm_rx, form_rx)
}

fn permission_queue() -> (Ui, Receiver<PendingJob>, Sender<Result>) {
    let mut ui = Ui::new(Handle::test_for_session("session"));
    ui.test_mark_ready();
    let (permissions, requests) = bounded(1);
    let (out, results) = bounded(1);
    ui.handle.permissions = permissions;
    ui.handle.results = results;
    (ui, requests, out)
}

mod diff_review;
mod form_shortcuts;
mod permission_guards;
mod permission_shortcuts;
mod question_guards;
mod question_shortcuts;
mod queue_and_recovery;
