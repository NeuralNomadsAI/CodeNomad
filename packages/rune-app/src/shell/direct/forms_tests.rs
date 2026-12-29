use super::{
    tests::{agent_msg, desktop_runtime, make_thread},
    *,
};
use codenomad_client::direct::{FormCard, FormStatus, MessageKind};
use rune::Runtime;
use serde_json::{Value, json};

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing `{key}`"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

pub(super) fn question(status: FormStatus, answer: Option<Value>) -> DirectThread {
    let mut message = agent_msg(
        "dth_form",
        "dmsg_form",
        MessageKind::Question,
        "Which database?\n• SQLite\n• Postgres",
        vec![],
        None,
    );
    message.form = Some(FormCard {
        id: "form_1".into(),
        session_id: "ses_dth_form".into(),
        title: "Question".into(),
        fields: vec![
            json!({
                "key": "q1", "type": "string", "title": "Database", "description": "Which database?",
                "required": true, "custom": true,
                "options": [
                    { "value": "sqlite", "label": "SQLite" },
                    { "value": "pg", "label": "Postgres" }
                ]
            }),
            json!({
                "key": "q2", "type": "multiselect", "title": "Targets", "description": "Which targets?",
                "required": true, "custom": true,
                "options": [{ "value": "web", "label": "Web" }, { "value": "ios", "label": "iOS" }]
            }),
        ],
        status,
        answer,
    });
    make_thread("dth_form", "Orion", 1, vec![message])
}

#[test]
fn a_question_is_answered_in_its_card_and_closes_when_settled() {
    let mut rt = desktop_runtime((1100.0, 900.0));
    rt.update(|s, tx| {
        s.shell
            .direct
            .apply_thread(question(FormStatus::Pending, None));
        open_inbox(s, tx);
        open_thread(s, "dth_form".into(), tx);
    });
    settle(&mut rt);

    let submit = "direct-form-submit-form_1";
    let option = |field: &str, value: &str| {
        crate::agent_forms::string_option_key(&format!("direct:form_1:{field}"), value)
    };
    let target = |field: &str, value: &str| {
        crate::agent_forms::multi_option_key(&format!("direct:form_1:{field}"), value)
    };

    // An unanswered required question sends nothing.
    click(&mut rt, &option("q1", "pg"));
    click(&mut rt, submit);
    assert!(rt.state.shell.direct.forms.test_requests.is_empty());

    click(&mut rt, &target("q2", "web"));
    // A refresh of the same card keeps the choices already made.
    rt.update(|s, _| {
        s.shell
            .direct
            .apply_thread(question(FormStatus::Pending, None))
    });
    settle(&mut rt);
    click(&mut rt, submit);
    click(&mut rt, submit);
    let answer = json!({ "q1": "pg", "q2": ["web"] });
    assert_eq!(
        rt.state.shell.direct.forms.test_requests,
        vec![("dth_form".into(), "form_1".into(), Some(answer.clone()))],
        "one answer, sent under the form's own ID"
    );

    rt.update(|s, _| {
        s.shell
            .direct
            .apply_thread(question(FormStatus::Answered, Some(answer)));
        // A response read before the answer arrives last.
        s.shell
            .direct
            .apply_thread(question(FormStatus::Pending, None));
    });
    settle(&mut rt);
    assert!(rt.find(submit).is_none());
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Answered") && tree.contains("• Postgres") && !tree.contains("SQLite"));
}

#[test]
fn a_question_can_be_dismissed_and_never_takes_the_free_reply() {
    let mut rt = desktop_runtime((1100.0, 900.0));
    let thread = question(FormStatus::Pending, None);
    assert!(latest_unanswered_agent_message(&thread).is_none());
    rt.update(|s, tx| {
        s.shell.direct.apply_thread(thread);
        open_inbox(s, tx);
        open_thread(s, "dth_form".into(), tx);
    });
    settle(&mut rt);
    click(&mut rt, "direct-form-cancel-form_1");
    assert_eq!(
        rt.state.shell.direct.forms.test_requests,
        vec![("dth_form".into(), "form_1".into(), None)]
    );
}

#[test]
fn a_renewed_connection_keeps_the_answer_and_waits_for_the_thread() {
    let mut rt = desktop_runtime((1100.0, 900.0));
    rt.update(|s, tx| {
        s.shell
            .direct
            .apply_thread(question(FormStatus::Pending, None));
        open_inbox(s, tx);
        open_thread(s, "dth_form".into(), tx);
    });
    settle(&mut rt);
    let option = crate::agent_forms::string_option_key("direct:form_1:q1", "pg");
    let target = crate::agent_forms::multi_option_key("direct:form_1:q2", "web");
    click(&mut rt, &option);
    click(&mut rt, &target);

    let (_answer, rx) = bounded(1);
    rt.update(|s, _| {
        let direct = &mut s.shell.direct;
        direct.forms.sending_for_test("form_1", "dth_form", rx);
        let backend = direct.bound.clone();
        direct.renew_backend(backend);
    });
    settle(&mut rt);
    assert!(!rt.state.shell.direct.forms.is_sending("form_1"));
    let submit = "direct-form-submit-form_1";
    click(&mut rt, submit);
    assert!(rt.state.shell.direct.forms.test_requests.is_empty());

    rt.update(|s, _| {
        s.shell
            .direct
            .apply_thread(question(FormStatus::Pending, None))
    });
    settle(&mut rt);
    click(&mut rt, submit);
    let answer = json!({ "q1": "pg", "q2": ["web"] });
    assert_eq!(
        rt.state.shell.direct.forms.test_requests,
        vec![("dth_form".into(), "form_1".into(), Some(answer))]
    );
}
