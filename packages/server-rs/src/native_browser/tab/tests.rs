use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use super::MAX_FILE_BYTES;
use super::command::{command, fields};
use super::protocol::{failure, map_error};

#[test]
fn upload_forwards_only_authorized_bytes_and_bounds_the_batch() {
    let action = json!({"ref":"@e4","paths":["../CV.pdf"]});
    let files = json!([{"id":"file_1","name":"CV.pdf","mime":"application/pdf","data":"YWJj"}]);
    assert_eq!(
        command("files.upload", &action, &files).unwrap(),
        json!({"action":"upload","ref":"e4","files":[{"name":"CV.pdf","data":"YWJj"}]})
    );
    assert!(command("files.upload", &action, &json!([])).is_err());
    assert!(command("files.upload", &action, &json!([{"name":"CV.pdf","data":"bad!"}])).is_err());
    let action = json!({"ref":"e4","paths":["one","two"]});
    let mut files = json!([
        {"name":"one","data":STANDARD.encode(vec![0; MAX_FILE_BYTES - 1])},
        {"name":"two","data":"YQ=="}
    ]);
    assert!(command("files.upload", &action, &files).is_ok());
    files[1]["data"] = json!("YWI=");
    assert!(command("files.upload", &action, &files).unwrap_err()["message"].as_str().unwrap().contains("5 MiB"));
    assert_eq!(map_error("files.upload", "File uploads are not supported on this platform")["code"], "unsupported");
}

#[test]
fn evaluate_maps_the_native_action_and_aliases() {
    for field in ["script", "expression", "code"] {
        let mut action = json!({"type":"evaluate","tabID":"tab_test","ref":"@e4"});
        action[field] = json!("(element) => element.id");
        assert!(fields("evaluate").unwrap().contains(&field));
        assert_eq!(
            command("evaluate", &action, &Value::Null).unwrap(),
            json!({"action":"evaluate","script":"(element) => element.id","ref":"e4"})
        );
    }
    assert_eq!(
        command("evaluate", &json!({"script":"return 1"}), &Value::Null).unwrap(),
        json!({"action":"evaluate","script":"return 1"})
    );
    for action in [
        json!({}),
        json!({"script":1}),
        json!({"script":"x","code":"y"}),
        json!({"script":"x","ref":"@@e4"}),
        json!({"script":"x","ref":false}),
        json!({"script":"😀".repeat(50_001)}),
    ] {
        assert_eq!(command("evaluate", &action, &Value::Null).unwrap_err()["code"], "operation_failed");
    }
    assert!(command("evaluate", &json!({"script":"😀".repeat(50_000)}), &Value::Null).is_ok());
    let frame = command("evaluate", &json!({"script":"x","frameID":"frame-1"}), &Value::Null).unwrap_err();
    assert_eq!(frame["code"], "unsupported");
    let message = frame["message"].as_str().unwrap();
    assert!(message.contains("frameID is not available in the CodeNomad browser"));
    assert!(message.contains("omit frameID") && message.contains("Use snapshot or find"));
}

#[test]
fn evaluate_formats_platform_and_proxy_refusals_but_preserves_exceptions() {
    for refusal in [
        "JavaScript evaluation is not supported on this platform",
        "This browser action is not supported on this platform",
        "JavaScript evaluation is not supported in proxied previews",
    ] {
        let result = map_error("evaluate", refusal);
        assert_eq!(result["code"], "unsupported");
        let message = result["message"].as_str().unwrap();
        assert!(message.contains("not available in the CodeNomad browser"));
        assert!(message.contains("snapshot or find") && message.contains("direct Windows Rune (WebView2)"));
    }
    let exception = "Page JavaScript threw an exception. Error: not supported after a navigation";
    assert_eq!(map_error("evaluate", exception), failure("operation_failed", exception));
}
