use super::{TestServer, test_backend};
use crate::agent_api::{Action, FormKind, FormOwner, FormReplyOutcome, ToolSource, forms};
use serde_json::json;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

fn sample_fields() -> serde_json::Value {
    json!([
        {
            "key": "q0",
            "title": "Target",
            "description": "Pick one",
            "type": "string",
            "options": [
                { "value": "A", "label": "A" },
                { "value": "B", "label": "B" }
            ],
            "custom": true
        },
        {
            "key": "q1",
            "title": "Mode",
            "description": "Pick another",
            "type": "string",
            "options": [
                { "value": "Fast", "label": "Fast" }
            ],
            "custom": true
        }
    ])
}

#[test]
fn native_question_form_sets_question_kind_with_verified_tool_provenance() {
    let payload = json!({
        "data": [
            {
                "id": "frm_q1",
                "sessionID": "ses_1",
                "title": "Questions",
                "metadata": {
                    "kind": "question",
                    "tool": { "messageID": "msg_1", "id": "call_1" },
                    "secret": "must-not-leak"
                },
                "fields": sample_fields()
            },
            {
                "id": "frm_q_provider_call",
                "sessionID": "ses_1",
                "title": "Questions",
                "metadata": {
                    "kind": "question",
                    "tool": { "messageID": "msg_2", "id": "functions.question:0" }
                },
                "fields": sample_fields()
            }
        ]
    });

    let decoded = forms(&payload, "ses_1").expect("valid session forms");
    assert_eq!(decoded.len(), 2);

    assert_eq!(decoded[0].kind, Some(FormKind::Question));
    assert!(decoded[0].is_question());
    assert!(!decoded[0].infer_websearch);
    assert_eq!(
        decoded[0].tool,
        Some(ToolSource {
            message: "msg_1".into(),
            call: "call_1".into(),
        })
    );
    assert_eq!(decoded[0].owner, FormOwner::Session);

    assert_eq!(decoded[1].kind, Some(FormKind::Question));
    assert!(decoded[1].is_question());
    assert!(!decoded[1].infer_websearch);
}

#[test]
fn non_question_or_unverified_forms_leave_kind_absent() {
    let payload = json!({
        "data": [
            {
                "id": "frm_title_only",
                "sessionID": "ses_1",
                "title": "Questions",
                "fields": sample_fields()
            },
            {
                "id": "frm_tool_without_kind",
                "sessionID": "ses_1",
                "title": "Questions",
                "metadata": {
                    "tool": { "messageID": "msg_1", "id": "call_1" }
                },
                "fields": sample_fields()
            },
            {
                "id": "frm_kind_without_tool",
                "sessionID": "ses_1",
                "title": "Questions",
                "metadata": {
                    "kind": "question"
                },
                "fields": sample_fields()
            },
            {
                "id": "frm_kind_bad_tool_message",
                "sessionID": "ses_1",
                "title": "Questions",
                "metadata": {
                    "kind": "question",
                    "tool": { "messageID": "bad/msg", "id": "call_1" }
                },
                "fields": sample_fields()
            },
            {
                "id": "frm_kind_blank_tool_call",
                "sessionID": "ses_1",
                "title": "Questions",
                "metadata": {
                    "kind": "question",
                    "tool": { "messageID": "msg_1", "id": "   " }
                },
                "fields": sample_fields()
            },
            {
                "id": "frm_kind_control_tool_call",
                "sessionID": "ses_1",
                "title": "Questions",
                "metadata": {
                    "kind": "question",
                    "tool": { "messageID": "msg_1", "id": "call\n1" }
                },
                "fields": sample_fields()
            },
            {
                "id": "frm_wrong_case",
                "sessionID": "ses_1",
                "title": "Questions",
                "metadata": {
                    "kind": "Question",
                    "tool": { "messageID": "msg_1", "id": "call_1" }
                },
                "fields": sample_fields()
            },
            {
                "id": "frm_trailing_space",
                "sessionID": "ses_1",
                "title": "Questions",
                "metadata": {
                    "kind": "question ",
                    "tool": { "messageID": "msg_1", "id": "call_1" }
                },
                "fields": sample_fields()
            },
            {
                "id": "frm_non_string_kind",
                "sessionID": "ses_1",
                "title": "Questions",
                "metadata": {
                    "kind": true,
                    "tool": { "messageID": "msg_1", "id": "call_1" }
                },
                "fields": sample_fields()
            },
            {
                "id": "frm_websearch",
                "sessionID": "ses_1",
                "title": "Web Search",
                "metadata": {
                    "kind": "websearch.provider"
                },
                "fields": [
                    {
                        "key": "provider",
                        "type": "string",
                        "required": true,
                        "options": [{ "value": "exa", "label": "Exa" }]
                    }
                ]
            }
        ]
    });

    let decoded = forms(&payload, "ses_1").expect("valid session forms");
    assert_eq!(decoded.len(), 10);
    for form in &decoded {
        assert_eq!(
            form.kind, None,
            "form {} must not be marked Question",
            form.id
        );
        assert!(
            !form.is_question(),
            "form {} must not report is_question",
            form.id
        );
    }
    let ws = decoded.iter().find(|f| f.id == "frm_websearch").unwrap();
    assert!(ws.infer_websearch, "websearch.provider must remain intact");
    assert_eq!(ws.kind, None);
    for form in decoded.iter().filter(|f| f.id != "frm_websearch") {
        assert!(!form.infer_websearch);
    }
}

#[test]
fn workspace_rows_mark_other_session_question_and_reject_global_spoof() {
    let rows = vec![
        json!({
            "id": "frm_global_spoof",
            "sessionID": "global",
            "title": "Questions",
            "metadata": {
                "kind": "question",
                "tool": { "messageID": "msg_1", "id": "call_1" }
            },
            "fields": sample_fields()
        }),
        json!({
            "id": "frm_other_session_q",
            "sessionID": "ses_other",
            "title": "Questions",
            "metadata": {
                "kind": "question",
                "tool": { "messageID": "msg_2", "id": "call_2" }
            },
            "fields": sample_fields()
        }),
        json!({
            "id": "frm_other_session_no_tool",
            "sessionID": "ses_other",
            "title": "Questions",
            "metadata": {
                "kind": "question"
            },
            "fields": sample_fields()
        }),
    ];

    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let complete = crate::agent_api::decode::decode_workspace_form_rows(
        &rows,
        "ses_active",
        true,
        &None,
        &mut seen,
        &mut out,
    );
    assert!(complete);
    assert_eq!(out.len(), 3);

    assert_eq!(out[0].owner, FormOwner::Global(None));
    assert_eq!(
        out[0].kind, None,
        "global forms must never be marked Question"
    );
    assert!(!out[0].is_question());

    assert_eq!(out[1].owner, FormOwner::OtherSession("ses_other".into()));
    assert_eq!(out[1].kind, Some(FormKind::Question));
    assert!(out[1].is_question());

    assert_eq!(out[2].owner, FormOwner::OtherSession("ses_other".into()));
    assert_eq!(out[2].kind, None);
    assert!(!out[2].is_question());
}

#[test]
fn direct_forms_decode_never_marks_global_session_id_as_question() {
    let payload = json!({
        "data": [
            {
                "id": "frm_global_direct",
                "sessionID": "global",
                "title": "Questions",
                "metadata": {
                    "kind": "question",
                    "tool": { "messageID": "msg_1", "id": "call_1" }
                },
                "fields": sample_fields()
            }
        ]
    });
    let decoded = forms(&payload, "global").expect("valid global rows");
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].kind, None);
    assert!(!decoded[0].is_question());
}

#[test]
fn answer_recheck_refuses_question_reclassified_to_ordinary_form_at_same_id_and_fields() {
    let fields_json = sample_fields();
    let fields = fields_json.as_array().unwrap().clone();
    let live_metadata = Arc::new(Mutex::new(Some(json!({
        "kind": "question",
        "tool": { "messageID": "msg_1", "id": "call_1" }
    }))));
    let post_count = Arc::new(AtomicUsize::new(0));
    let meta_srv = live_metadata.clone();
    let fields_srv = fields_json.clone();
    let posts_srv = post_count.clone();
    let server = TestServer::spawn(move |line, _| {
        if line.starts_with("GET ") && line.contains("/session/ses_q/form") {
            let mut row = json!({
                "id": "frm_same",
                "sessionID": "ses_q",
                "title": "Questions",
                "fields": fields_srv
            });
            if let Some(meta) = meta_srv.lock().unwrap().clone() {
                row["metadata"] = meta;
            }
            json!({ "data": [row] }).to_string()
        } else if line.starts_with("POST ") && line.contains("/session/ses_q/form/frm_same/reply") {
            posts_srv.fetch_add(1, Ordering::SeqCst);
            r#"{"ok":true}"#.into()
        } else {
            r#"{"data":[]}"#.into()
        }
    });
    let backend = test_backend(server.addr, "ses_q");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let answer_as_question = Action::Answer(
        "frm_same".into(),
        json!({ "q0": "A" }),
        fields.clone(),
        FormOwner::Session,
        Some(FormKind::Question),
    );
    let answer_as_form = Action::Answer(
        "frm_same".into(),
        json!({ "q0": "A" }),
        fields,
        FormOwner::Session,
        None,
    );

    // Live request is a verified Question: matching kind posts once; plain-Form expectation fails before POST.
    assert_eq!(
        rt.block_on(backend.agent_form_action(&answer_as_question)),
        FormReplyOutcome::Ok
    );
    assert_eq!(post_count.load(Ordering::SeqCst), 1);

    assert_eq!(
        rt.block_on(backend.agent_form_action(&answer_as_form)),
        FormReplyOutcome::Failed
    );
    assert!(rt.block_on(backend.agent_action(&answer_as_form)).is_err());
    assert_eq!(
        post_count.load(Ordering::SeqCst),
        1,
        "kind mismatch (Form -> Question) must never send POST"
    );

    // Reclassify live request at the exact same ID and fields to an ordinary Form (no metadata).
    *live_metadata.lock().unwrap() = None;
    assert_eq!(
        rt.block_on(backend.agent_form_action(&answer_as_question)),
        FormReplyOutcome::Failed
    );
    assert!(
        rt.block_on(backend.agent_action(&answer_as_question))
            .is_err()
    );
    assert_eq!(
        post_count.load(Ordering::SeqCst),
        1,
        "reclassified Question -> ordinary Form must be refused before POST"
    );

    // Also refuse when metadata keeps kind="question" but drops tool provenance.
    *live_metadata.lock().unwrap() = Some(json!({ "kind": "question" }));
    assert_eq!(
        rt.block_on(backend.agent_form_action(&answer_as_question)),
        FormReplyOutcome::Failed
    );
    assert!(
        rt.block_on(backend.agent_action(&answer_as_question))
            .is_err()
    );
    assert_eq!(
        post_count.load(Ordering::SeqCst),
        1,
        "loss of tool provenance must be refused before POST"
    );

    // Matching ordinary Form kind succeeds.
    *live_metadata.lock().unwrap() = None;
    assert_eq!(
        rt.block_on(backend.agent_form_action(&answer_as_form)),
        FormReplyOutcome::Ok
    );
    assert_eq!(post_count.load(Ordering::SeqCst), 2);
}
