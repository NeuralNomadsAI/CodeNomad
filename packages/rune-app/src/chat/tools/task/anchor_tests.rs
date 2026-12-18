use crate::history;
use serde_json::json;

mod anchoring;
mod clipping_stability;
mod nested_and_links;
mod reveal_and_protection;

fn child_steps_page_from(start: usize, count: usize, older: bool, payload: &str) -> history::Page {
    let tools: Vec<_> = (start..start + count)
        .map(|i| {
            json!({
                "type": "tool",
                "id": format!("step_{i}"),
                "name": "read",
                "state": {
                    "status": "completed",
                    "input": {"filePath": format!("f_{i:03}.rs")},
                    "content": [{"type": "text", "text": payload}]
                }
            })
        })
        .collect();
    let mut page = json!({
        "status": "window",
        "latest": true,
        "messages": [{
            "id": "child_msg",
            "type": "assistant",
            "time": {"completed": 1},
            "content": tools
        }]
    });
    if older {
        page["older"] = json!({"kind": "before", "messageID": "child_msg"});
    }
    history::decode(page).unwrap()
}

fn child_steps_page(count: usize, older: bool, payload: &str) -> history::Page {
    child_steps_page_from(0, count, older, payload)
}
