//! Passive Code Mode transcript details.
pub(super) use super::execute_output::formatted_output;
use super::{TOOL_LIMIT, input_json, window};
use crate::{
    State,
    chat::document::{self, HIGHLIGHT_LIMIT},
    content::Tool,
    screen,
    strings::{locale, t},
};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, catalogue, layout::Layout, timeline::search::Query, tool_card, transcript,
};
use serde_json::Value;
use std::sync::Arc;

const CALL_LIMIT: usize = 200;

fn calls(tool: &Tool) -> impl Iterator<Item = (&str, &'static str, &Value)> + Clone {
    tool.metadata["toolCalls"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|call| {
            let name = call["tool"].as_str().filter(|name| !name.is_empty())?;
            let status = match call["status"].as_str()? {
                "running" => "toolCall.status.running",
                "completed" => "toolCall.status.completed",
                "error" => "toolCall.status.error",
                "interrupted" => "sessionList.status.interrupted",
                _ => return None,
            };
            Some((name, status, &call["input"]))
        })
}

pub(super) fn title(tool: &Tool) -> String {
    let mut counts = std::collections::HashMap::<&str, usize>::new();
    let mut first = Vec::new();
    for (name, _, _) in calls(tool) {
        let count = counts.entry(name).or_default();
        if *count == 0 && first.len() < 4 {
            first.push(name);
        }
        *count += 1;
    }
    let omitted = counts.len().saturating_sub(4);
    let summary = first
        .into_iter()
        .map(|name| {
            let count = counts[name];
            let name: String = name.chars().take(50).collect();
            if count > 1 {
                format!("{name} ×{count}")
            } else {
                name
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    let mut title = t("toolCall.execute.script").to_owned();
    if !summary.is_empty() {
        title.push_str(" · ");
        title.push_str(&summary);
    }
    if omitted > 0 {
        title.push_str(&format!(" +{omitted}"));
    }
    title
}

pub(super) fn view(
    s: &State,
    message: &str,
    key: &str,
    tool: &Arc<Tool>,
    query: Option<Query<'_>>,
) -> Option<El> {
    let code = tool.input["code"]
        .as_str()
        .filter(|code| !code.trim().is_empty());
    let calls = calls(tool);
    let count = calls.clone().count();
    let has_files = tool.metadata["files"]
        .as_array()
        .is_some_and(|files| !files.is_empty());
    if code.is_none() && count == 0 && !has_files {
        return None;
    }
    let active = query.is_some_and(|q| q.active);
    let limit = document::search_limit_for(s, key, query);
    let mut body = col().full_width().separate(Space::Sm);
    let wrap = !s.transcript_display.toggled(&format!("{key}-wrap"));
    if let Some(code) = code {
        body = body.child(crate::chat::reading::inner_scroller(
            tool_card::tool_pane(
                window(
                    s,
                    format!("{key}-execute-script"),
                    &[code],
                    limit,
                    |shown, units| {
                        tool_card::search_code(
                            shown,
                            "javascript",
                            tool.status != "running" && units <= HIGHLIGHT_LIMIT,
                            wrap,
                            query,
                        )
                    },
                ),
                false,
            ),
            !wrap,
        ));
    }
    if count > 0 {
        let mut list = col()
            .role("list")
            .label(t("toolCall.execute.calls"))
            .separate(Space::Sm);
        let search_id = active
            .then(|| {
                s.transcript_display
                    .search_highlight
                    .as_ref()
                    .map(|hit| hit.id)
            })
            .flatten()
            .unwrap_or(0);
        for (index, (name, status, input)) in calls.take(CALL_LIMIT).enumerate() {
            let call = format!("{key}-execute-call-{index}");
            let manual = s.transcript_display.toggled(&call);
            let rendered_input = (input.is_object() && (manual || active))
                .then(|| input_json(input, TOOL_LIMIT, false))
                .flatten();
            let search_match = active
                && rendered_input
                    .as_deref()
                    .is_some_and(|text| query.is_some_and(|q| q.matches(text)));
            let expanded = if search_match {
                s.transcript_display
                    .execute_search_expanded(search_id, &call, true)
            } else {
                manual
            };
            let name: String = name.chars().take(250).collect();
            let status_kind = match status {
                "toolCall.status.completed" => transcript::ToolStatus::Completed,
                "toolCall.status.running" => transcript::ToolStatus::Running,
                "toolCall.status.error" => transcript::ToolStatus::Error,
                _ => transcript::ToolStatus::Unknown,
            };
            let toggle = call.clone();
            let mut row =
                col()
                    .key(call.clone())
                    .role("listitem")
                    .child(transcript::nested_tool_header(
                        input.is_object().then(|| format!("toggle-{call}")),
                        &name,
                        expanded,
                        status_kind,
                        t(status),
                        super::compact_tool_status(s),
                        screen::action(&s.input_scope, move |s| {
                            if search_match {
                                super::Display::set_execute_search_expanded(
                                    s, search_id, &toggle, !expanded,
                                );
                            } else {
                                super::Display::toggle(s, &toggle);
                            }
                        }),
                    ));
            if expanded && input.is_object() {
                row = row.child(if let Some(input) = rendered_input {
                    crate::chat::reading::inner_scroller(
                        tool_card::tool_pane(
                            window(
                                s,
                                format!("{call}-input"),
                                &[&input],
                                TOOL_LIMIT,
                                |shown, units| {
                                    tool_card::search_code(
                                        shown,
                                        "json",
                                        tool.status != "running" && units <= HIGHLIGHT_LIMIT,
                                        wrap,
                                        query,
                                    )
                                },
                            ),
                            false,
                        ),
                        !wrap,
                    )
                } else {
                    text(t("toolCall.output.tooLarge"))
                });
            }
            list = list.child(row);
        }
        if count > CALL_LIMIT {
            list = list.child(text(catalogue::format(
                locale(),
                "toolCall.execute.more",
                &[("count", &(count - CALL_LIMIT).to_string())],
            )));
        }
        body = body.child(list);
    }
    let files = has_files
        .then(|| super::apply_patch::view_files(s, message, key, tool, query, false))
        .flatten();
    if code.is_none() && count == 0 && files.is_none() {
        return None;
    }
    if let Some(files) = files {
        body = body.child(files);
    }
    Some(body)
}

pub(super) fn notice(tool: &Tool) -> Option<El> {
    if tool.metadata["truncated"] != true {
        return None;
    }
    let path: String = tool.metadata["fullOutputPath"]
        .as_str()
        .or_else(|| tool.metadata["outputPath"].as_str())
        .unwrap_or_default()
        .chars()
        .take(500)
        .collect();
    Some(text(format!("{} {path}", t("toolCall.execute.truncated"))).wrap())
}

#[cfg(test)]
#[test]
fn execute_progress_is_rendered_and_keeps_an_open_call() {
    use crate::{Phase, content::Part, history, init, transport::Event};
    use rune::{Env, Runtime};
    use serde_json::json;

    let row = |status| {
        history::decode_message(&json!({"id":"step","type":"assistant","content":[{
            "type":"tool","id":"call","name":"execute","state":{"status":"running",
                "input":{"code":"// fixture script"},"metadata":{"toolCalls":[
                    {"tool":"sample_then","status":status,"input":{"marker":"visible argument"}},
                    {"tool":"interrupted_call","status":"interrupted"},
                    {"tool":"not a native status","status":"unknown"}
                ]}}
        }]}))
        .unwrap()
    };
    let mut state = init();
    state.phase = Phase::Streaming;
    state.messages.push(row("running").into());
    let (out, queue) = crate::bounded(4);
    state.incoming = Some(queue);
    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 900.0),
        Env::new(false, 1.0),
    );
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    let (x, y) = rt.find("toggle-tool-step:4:call-execute-call-0").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
    }
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("visible argument") && tree.contains("Nested tool calls"));
    assert!(tree.contains("interrupted_call") && tree.contains("Interrupted"));
    assert!(!tree.contains("not a native status"));
    let [Part::Tool(tool)] = &row("completed").parts[..] else {
        panic!("expected execute")
    };
    out.try_send(Event::Tool("step".into(), tool.clone()))
        .unwrap();
    rt.frame(0.02);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Completed") && tree.contains("visible argument"));
}

#[cfg(test)]
#[test]
fn execute_pretty_output_keeps_warnings_and_rejects_deep_output() {
    let out = formatted_output("{\"ok\":true}\n\nWarnings:\nfixture").unwrap();
    assert_eq!(out.text, "{\n  \"ok\": true\n}\n\nWarnings:\nfixture");
    assert_eq!(out.language, None);
    assert_eq!(
        formatted_output(&format!("{}0{}", "[".repeat(65), "]".repeat(65))),
        None
    );
}

#[cfg(test)]
#[test]
fn execute_readable_output_renders_unwrapped_and_copies_raw_verbatim() {
    use crate::{Phase, history, init};
    use rune::{Env, Runtime};
    use serde_json::json;

    let raw = "{\"exitCode\":0,\"stdout\":\"line 1\\n\\\"quoted\\\"\\nline 3\"}";
    let row = history::decode_message(&json!({
        "id": "step",
        "type": "assistant",
        "time": {"completed": 2},
        "content": [{
            "type": "tool",
            "id": "exec",
            "name": "execute",
            "state": {
                "status": "completed",
                "input": {"code": "return run()"},
                "content": [{"type": "text", "text": raw}]
            }
        }]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    let key = super::tool_key("step", "exec");
    super::Display::set_expanded(&mut state, &key, true);
    state.messages.push(row.into());
    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 760.0),
        Env::new(false, 1.0),
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.frame(0.0);
    let rendered = rt
        .elements()
        .into_iter()
        .filter_map(|el| el.text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        rendered.contains("exitCode: 0\nstdout: |\n  line 1\n  \"quoted\"\n  line 3"),
        "{rendered}"
    );
    let (cx, cy) = rt.find(&format!("copy-{key}-output")).unwrap();
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.02);
    assert_eq!(clipboard.text().unwrap().as_str(), raw);
}

#[cfg(test)]
#[test]
fn execute_summary_counts_past_the_render_limit_and_reports_native_error() {
    use crate::{Phase, content::Part, history, init};
    use rune::{Env, Runtime};
    use serde_json::json;
    let calls: Vec<_> = (0..201)
        .map(|_| json!({"tool":"sample","status":"completed"}))
        .collect();
    let row = history::decode_message(&json!({"id":"step","type":"assistant","time":{"completed":2},"content":[
        {"type":"tool","id":"exec","name":"execute","state":{"status":"completed","metadata":{"toolCalls":calls,"error":true}}},
        {"type":"tool","id":"read","name":"read","state":{"status":"completed","metadata":{"error":true}}}
    ]})).unwrap();
    let Part::Tool(tool) = &row.parts[0] else {
        panic!("expected execute")
    };
    assert!(title(tool).contains("sample ×201"));
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages.push(row.into());
    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 760.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let status = |tool: &str, label: &str| {
        rt.elements()
            .into_iter()
            .any(|element| element.path.contains(tool) && element.text.as_deref() == Some(label))
    };
    assert!(status("tool-step:4:exec", "Error"));
    assert!(status("tool-step:4:read", "Completed"));
}

#[cfg(test)]
#[test]
fn execute_renders_file_diffs_in_order_handles_patchless_stats_and_live_updates() {
    use crate::{Phase, content::Part, history, init, transport::Event};
    use rune::{Env, Runtime};
    use serde_json::json;

    let first_v1 = "Index: /project/src/first.rs\n===\n--- /project/src/first.rs\n+++ /project/src/first.rs\n@@ -1,1 +1,2 @@\n-oldFirst\n+newFirst\n+extraFirst\n";
    let first_v2 = "Index: /project/src/first.rs\n===\n--- /project/src/first.rs\n+++ /project/src/first.rs\n@@ -1,1 +1,2 @@\n-oldFirst\n+updatedFirst\n+extraFirst\n";
    let added = "--- /dev/null\n+++ /project/src/added.rs\n@@ -0,0 +1,1 @@\n+createdLine\n";
    let deleted = "--- /project/src/deleted.rs\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-deletedLine\n";
    let live_added = "--- /dev/null\n+++ /project/src/live.rs\n@@ -0,0 +1,1 @@\n+liveAddedLine\n";

    let make_row = |files: Value| {
        history::decode_message(&json!({
            "id":"exec_msg","type":"assistant","content":[{
                "type":"tool","id":"ex","name":"execute","state":{
                    "status":"running",
                    "input":{"code":"await tools.edit({});"},
                    "metadata":{
                        "toolCalls":[{"tool":"edit","status":"completed","input":{"filePath":"src/first.rs"}}],
                        "files": files
                    }
                }
            }]
        }))
        .unwrap()
    };

    let initial_files = json!([
        {"file":"/project/src/first.rs","status":"modified","additions":2,"deletions":1,"patch":first_v1},
        {"file":"/project/src/added.rs","status":"added","additions":1,"deletions":0,"patch":added},
        {"file":"/project/src/deleted.rs","status":"deleted","additions":0,"deletions":1,"patch":deleted},
        {"file":"/project/assets/big.bin","status":"modified","additions":12,"deletions":4}
    ]);
    let updated_files = json!([
        {"file":"/project/src/first.rs","status":"modified","additions":2,"deletions":1,"patch":first_v2},
        {"file":"/project/src/added.rs","status":"added","additions":1,"deletions":0,"patch":added},
        {"file":"/project/src/deleted.rs","status":"deleted","additions":0,"deletions":1,"patch":deleted},
        {"file":"/project/assets/big.bin","status":"modified","additions":12,"deletions":4},
        {"file":"/project/src/live.rs","status":"added","additions":1,"deletions":0,"patch":live_added}
    ]);

    let mut state = init();
    state.phase = Phase::Streaming;
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:1").unwrap();
    backend.workspace = "owned".into();
    backend.session = "session".into();
    backend.session_directory = Some("/project".into());
    crate::git::connected_placed(&mut state, &backend, "root");
    state.messages.push(make_row(initial_files).into());
    let (out, queue) = crate::bounded(4);
    state.incoming = Some(queue);
    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (1000.0, 1400.0),
        Env::new(false, 1.0),
    );
    rt.poll = Some(crate::poll);
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    for _ in 0..20 {
        rt.frame(0.02);
    }

    let tree = rt.accessibility_json().to_string();
    for expected in [
        "Modified · src/first.rs",
        "Added · src/added.rs",
        "Deleted · src/deleted.rs",
        "Modified · assets/big.bin",
        "newFirst",
        "createdLine",
        "deletedLine",
        "+12",
        "-4",
    ] {
        assert!(tree.contains(expected), "missing {expected:?} in: {tree}");
    }

    let prefix = "tool-exec_msg:2:ex";
    let call_pos = rt
        .find(&format!("toggle-{prefix}-execute-call-0"))
        .expect("nested call toggle");
    let first_mode = rt
        .find(&format!("{prefix}-patch-0-mode"))
        .expect("first diff mode");
    let second_mode = rt
        .find(&format!("{prefix}-patch-1-mode"))
        .expect("second diff mode");
    let third_mode = rt
        .find(&format!("{prefix}-patch-2-mode"))
        .expect("third diff mode");
    assert!(
        call_pos.1 < first_mode.1 && first_mode.1 < second_mode.1 && second_mode.1 < third_mode.1,
        "file diffs must render in order below nested calls"
    );
    assert!(rt.find(&format!("{prefix}-patch-3-mode")).is_none());

    let (cx, cy) = rt
        .find(&format!("{prefix}-patch-0-copy-patch"))
        .expect("copy first patch");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.02);
    assert_eq!(
        clipboard.text().unwrap().as_str(),
        format!("M src/first.rs\n{first_v1}")
    );

    // Live progress update while running updates existing patch and appends new file.
    let [Part::Tool(next)] = &make_row(updated_files).parts[..] else {
        panic!("expected execute tool")
    };
    out.try_send(Event::Tool("exec_msg".into(), next.clone()))
        .unwrap();
    for _ in 0..20 {
        rt.frame(0.02);
    }
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("updatedFirst"),
        "updated patch missing: {tree}"
    );
    assert!(
        tree.contains("Added · src/live.rs") && tree.contains("liveAddedLine"),
        "appended live file missing: {tree}"
    );
    assert!(rt.find(&format!("{prefix}-patch-4-mode")).is_some());
}

#[cfg(test)]
#[test]
fn execute_files_only_body_renders_and_highlights_search_hits() {
    use crate::{Phase, history, init};
    use rune::{Env, Runtime};
    use serde_json::json;

    let row = history::decode_message(&json!({
        "id":"exec_only","type":"assistant","time":{"completed":2},"content":[{
            "type":"tool","id":"ex1","name":"execute","state":{
                "status":"completed",
                "input":{},
                "metadata":{
                    "files":[{
                        "file":"src/only.rs",
                        "status":"modified",
                        "additions":1,
                        "deletions":1,
                        "patch":"@@ -1 +1 @@\n-before\n+EXEC_DIFF_NEEDLE\n"
                    }]
                }
            }
        }]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    let hit = codenomad_client::search::Hit {
        session: "s".into(),
        message: "exec_only".into(),
        role: "assistant".into(),
        part: 0,
        kind: codenomad_client::search::Kind::Tool,
        excerpt: String::new(),
    };
    state.transcript_display.search_highlight = Some(crate::chat::search_hit::SearchHit::new(
        &hit,
        "EXEC_DIFF_NEEDLE",
        false,
    ));
    state.messages.push(row.into());
    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 800.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.02);
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("Modified · src/only.rs") && tree.contains("EXEC_DIFF_NEEDLE"),
        "files-only execute card missing diff content: {tree}"
    );
    assert!(rt.find("history-search-match").is_some());
}

#[cfg(test)]
#[test]
fn execute_search_claims_script_match_before_file_diff_cards() {
    use crate::{Phase, history, init};
    use rune::{Env, Runtime};
    use serde_json::json;

    let row = history::decode_message(&json!({
        "id":"exec_order","type":"assistant","time":{"completed":2},"content":[{
            "type":"tool","id":"ex1","name":"execute","state":{
                "status":"completed",
                "input":{"code":"const token = \"SHARED_SEARCH_NEEDLE\";"},
                "metadata":{
                    "files":[{
                        "file":"src/shared.rs",
                        "status":"modified",
                        "additions":1,
                        "deletions":1,
                        "patch":"@@ -1 +1 @@\n-old\n+SHARED_SEARCH_NEEDLE\n"
                    }]
                }
            }
        }]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    let hit = codenomad_client::search::Hit {
        session: "s".into(),
        message: "exec_order".into(),
        role: "assistant".into(),
        part: 0,
        kind: codenomad_client::search::Kind::Tool,
        excerpt: String::new(),
    };
    state.transcript_display.search_highlight = Some(crate::chat::search_hit::SearchHit::new(
        &hit,
        "SHARED_SEARCH_NEEDLE",
        false,
    ));
    state.messages.push(row.into());
    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 900.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.02);
    let prefix = "tool-exec_order:3:ex1";
    let match_pos = rt
        .find("history-search-match")
        .expect("search match anchor");
    let diff_copy_pos = rt
        .find(&format!("{prefix}-patch-0-copy-patch"))
        .expect("file diff card");
    assert!(
        match_pos.1 < diff_copy_pos.1,
        "history-search-match ({match_pos:?}) should claim the script above the diff card ({diff_copy_pos:?})"
    );
}
