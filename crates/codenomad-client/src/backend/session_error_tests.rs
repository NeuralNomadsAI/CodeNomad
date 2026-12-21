use super::{Backend, history_stamp};
use serde_json::{Value, json};

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn client_http_recent_errors_are_scoped_to_the_attested_server() {
    let connect = |server: &str| {
        let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        assert!(backend.client.attest(server, vec![]));
        backend.workspace = "ws_reused".into();
        backend.session = "ses_reused".into();
        backend
    };
    let first = connect("first");
    let replacement = connect("replacement");
    first.set_session_retry(Some("Retry scheduled".into()));
    assert_eq!(
        first.clone().recent_session_errors(&[]),
        ["Retry scheduled"]
    );
    let errors = replacement.recent_session_errors(&[]);
    first.clear_session_errors();
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn extract_message_error_matches_legacy_assistant_compaction_and_idle_shapes() {
    assert_eq!(
        Backend::extract_message_error(&json!({
            "type": "assistant",
            "error": { "data": { "message": "Provider quota exceeded" }, "message": "fallback" }
        }))
        .as_deref(),
        Some("Provider quota exceeded")
    );
    assert_eq!(
        Backend::extract_message_error(&json!({
            "type": "assistant",
            "error": { "message": "Authentication expired" }
        }))
        .as_deref(),
        Some("Authentication expired")
    );
    assert_eq!(
        Backend::extract_message_error(&json!({
            "type": "compaction",
            "status": "failed",
            "error": { "message": "Compaction failed" }
        }))
        .as_deref(),
        Some("Compaction failed")
    );
    assert_eq!(
        Backend::extract_message_error(&json!({
            "type": "idle",
            "outcome": "failed",
            "error": { "message": "Execution aborted" }
        }))
        .as_deref(),
        Some("Execution aborted")
    );
    // Tool parts, succeeded idle, and user messages never produce session/message errors.
    assert_eq!(
        Backend::extract_message_error(&json!({
            "type": "idle",
            "outcome": "succeeded",
            "error": { "message": "ignored" }
        })),
        None
    );
    assert_eq!(
        Backend::extract_message_error(&json!({
            "type": "user",
            "error": { "message": "ignored" }
        })),
        None
    );
}

#[test]
fn recent_session_errors_prioritizes_retry_deduplicates_and_caps_at_three() {
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "ws_err".into();
    backend.session = "ses_err".into();
    backend.clear_session_errors();

    let long_msg = "x".repeat(600);
    backend.set_session_retry(Some("Rate limited".into()));
    backend.record_message_error("m4", "Rate limited".into());
    backend.record_message_error("m3", long_msg);
    backend.record_message_error("m2", "Invalid API key".into());
    backend.record_message_error("m1", "Fourth older error".into());

    let errors = backend.recent_session_errors(&["m4", "m3", "m2", "m1"]);
    assert_eq!(errors.len(), 3);
    assert_eq!(errors[0], "Rate limited");
    assert_eq!(errors[1].len(), 500);
    assert_eq!(errors[2], "Invalid API key");

    backend.set_session_retry(None);
    let after_clear = backend.recent_session_errors(&["m3", "m2", "m1"]);
    assert_eq!(after_clear.len(), 3);
    assert_eq!(after_clear[1], "Invalid API key");
    assert_eq!(after_clear[2], "Fourth older error");
    backend.clear_session_errors();
}

#[test]
fn structured_session_errors_preserve_error_type() {
    let go = Backend::extract_message_error_detail(&json!({
        "type": "assistant",
        "error": { "type": "provider.go-access", "message": "OpenCode Go plan required" }
    }))
    .expect("structured provider.go-access error");
    assert_eq!(go.error_type.as_deref(), Some("provider.go-access"));
    assert_eq!(go.message, "OpenCode Go plan required");

    let empty = Backend::extract_error(&json!({
        "type": "empty-response",
        "message": ""
    }))
    .expect("type-only empty-response error");
    assert_eq!(empty.error_type.as_deref(), Some("empty-response"));
    assert_eq!(empty.message, "empty-response");

    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "ws_typed".into();
    backend.session = "ses_typed".into();
    backend.clear_session_errors();
    backend.set_session_retry_detail(Some(go.clone()));
    backend.record_message_error_detail("m1", empty.clone());
    assert_eq!(
        backend.recent_session_error_details(&["m1"]),
        vec![go, empty]
    );
    backend.clear_session_errors();
}

#[test]
fn history_stamp_is_invariant_to_revert_object_key_order() {
    let insertion_order: Value = serde_json::from_str(
        r#"{"id":"ses_1","projectID":"proj_1","location":{"directory":"/repo"},"revert":{"messageID":"msg_1","snapshot":"snap_1","files":[{"z":1,"a":2}]}}"#,
    )
    .unwrap();
    let sorted_order: Value = serde_json::from_str(
        r#"{"id":"ses_1","projectID":"proj_1","location":{"directory":"/repo"},"revert":{"files":[{"a":2,"z":1}],"messageID":"msg_1","snapshot":"snap_1"}}"#,
    )
    .unwrap();
    let expected = crate::speech::sha256_bytes_hex(
        br#"["ses_1","proj_1","/repo",{"files":[{"a":2,"z":1}],"messageID":"msg_1","snapshot":"snap_1"}]"#,
    );
    assert_eq!(history_stamp(&insertion_order), expected);
    assert_eq!(history_stamp(&sorted_order), expected);

    let unreverted = json!({
        "id": "ses_1",
        "projectID": "proj_1",
        "location": { "directory": "/repo" }
    });
    assert_eq!(
        history_stamp(&unreverted),
        crate::speech::sha256_bytes_hex(br#"["ses_1","proj_1","/repo",null]"#)
    );
}
