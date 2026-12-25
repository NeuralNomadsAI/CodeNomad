use super::*;
use crate::chat::search_hit::{Landing, SearchHit};
use crate::transport::Event;
use codenomad_client::{
    bounded,
    history::Page,
    search::{Hit, Kind as SearchKind},
};
use rune::{Env, Runtime};
use serde_json::json;

fn shell_fixture_messages() -> Vec<crate::history::Row> {
    let created = 1_764_393_720_000u64;
    [
        json!({
            "id": "user-prompt",
            "type": "user",
            "time": { "created": created },
            "text": "Check the workspace."
        }),
        json!({
            "id": "assistant-answer",
            "type": "assistant",
            "time": { "created": created + 1000, "completed": created + 5000 },
            "content": [
                { "type": "text", "text": "The workspace is clean." },
                {
                    "id": "agent-shell-tool",
                    "type": "tool",
                    "name": "bash",
                    "time": { "created": created + 2000, "completed": created + 2600 },
                    "state": {
                        "status": "completed",
                        "input": { "command": "git status --short", "description": "check the working tree" },
                        "metadata": {},
                        "content": [{ "type": "text", "text": "nothing to commit, working tree clean" }]
                    }
                }
            ]
        }),
        json!({
            "id": "shell-failed",
            "type": "shell",
            "shellID": "shl_failed",
            "command": "grep missing-word /fixture/notes.txt",
            "status": "exited",
            "exit": 2,
            "output": { "output": "grep: /fixture/notes.txt: No such file or directory\n" },
            "time": { "created": created + 2000, "completed": created + 2400 }
        }),
        json!({
            "id": "shell-success",
            "type": "shell",
            "shellID": "shl_success",
            "command": "echo SHELL_MODE_FIXTURE_OK",
            "status": "exited",
            "exit": 0,
            "output": { "output": "SHELL_MODE_FIXTURE_OK\n" },
            "time": { "created": created + 4000, "completed": created + 4200 }
        }),
        json!({
            "id": "shell-running",
            "type": "shell",
            "shellID": "shl_running",
            "command": "sleep 30",
            "status": "running",
            "time": { "created": created + 6000 }
        }),
        json!({
            "id": "shell-cancelled",
            "type": "shell",
            "command": "npm run watch",
            "status": "killed",
            "time": { "created": created + 7000, "completed": created + 7500 }
        }),
        json!({
            "id": "shell-timeout",
            "type": "shell",
            "command": "curl slow.invalid",
            "status": "timeout",
            "output": { "output": "connecting...\n" },
            "time": { "created": created + 8000, "completed": created + 18000 }
        }),
        json!({
            "id": "hidden-synthetic",
            "type": "synthetic",
            "text": "HIDDEN_SYNTHETIC_SHOULD_NOT_SHOW",
            "time": { "created": created + 9000 }
        }),
        json!({
            "id": "hidden-idle",
            "type": "idle",
            "time": { "created": created + 9100 }
        }),
        json!({
            "id": "hidden-skill",
            "type": "skill",
            "text": "HIDDEN_SKILL_SHOULD_NOT_SHOW",
            "time": { "created": created + 9200 }
        }),
    ]
    .into_iter()
    .map(|row| crate::history::decode_message(&row).unwrap().into())
    .collect()
}

fn render_messages(s: &State) -> El {
    crate::strings::with_locale("en", || {
        col()
            .full_width()
            .children((0..s.messages.len()).map(|i| message(s, i)))
    })
}

#[test]
fn shell_messages_render_commands_outputs_statuses_and_keep_synthetic_rows_hidden() {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    s.messages = shell_fixture_messages();
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "toolCallExpansionDefaults": {
                "preset": "custom",
                "thinking": "collapsed",
                "tools": { "bash": "expanded", "other": "expanded" }
            }
        }),
    );

    let mut rt = Runtime::new(
        s,
        |s, cx| rune_theme_codenomad::layout::render(cx, |_| render_messages(s)),
        (1100.0, 2400.0),
        Env::new(false, 1.0),
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.frame(0.02);

    let tree = rt.accessibility_json().to_string();
    // Completed shell command renders command and output.
    assert!(tree.contains("$ echo SHELL_MODE_FIXTURE_OK"));
    assert!(tree.contains("SHELL_MODE_FIXTURE_OK"));
    // Running shell command renders command and Running status without background/delete actions.
    assert!(tree.contains("$ sleep 30"));
    assert!(tree.contains("Running"));
    let running_key = tools::tool_key("shell-running", "shell-running");
    assert!(rt.find(&format!("toggle-{running_key}")).is_some());
    assert!(
        rt.find(&format!("background-{running_key}")).is_none(),
        "user shell card must not expose background toggle"
    );
    assert!(
        rt.find(&format!("delete-{running_key}")).is_none(),
        "user shell card must not expose delete-part action"
    );
    // Failed, cancelled, and timed-out shell commands keep output and show localized errors.
    assert!(tree.contains("$ grep missing-word /fixture/notes.txt"));
    assert!(tree.contains("grep: /fixture/notes.txt: No such file or directory"));
    assert!(tree.contains("Command exited with code 2"));
    assert!(tree.contains("Command cancelled"));
    assert!(tree.contains("Command timed out"));
    assert!(tree.contains("connecting..."));

    // Copy action on user shell card copies "$ command\noutput".
    let success_key = tools::tool_key("shell-success", "shell-success");
    let (cx, cy) = rt.find(&format!("copy-{success_key}-output")).unwrap();
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.02);
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some("$ echo SHELL_MODE_FIXTURE_OK\nSHELL_MODE_FIXTURE_OK\n")
    );

    // Every shell block mounts, while normal hidden rows render no child nodes.
    let elements = rt.elements();
    for id in [
        "shell-failed",
        "shell-success",
        "shell-running",
        "shell-cancelled",
        "shell-timeout",
    ] {
        let key = tools::tool_key(id, id);
        assert!(
            elements
                .iter()
                .any(|e| e.key.as_deref() == Some(key.as_str())),
            "missing shell card {id}"
        );
    }
    assert!(!tree.contains("HIDDEN_SYNTHETIC_SHOULD_NOT_SHOW"));
    assert!(!tree.contains("HIDDEN_SKILL_SHOULD_NOT_SHOW"));
    for hidden_id in ["hidden-synthetic", "hidden-idle", "hidden-skill"] {
        let row = elements
            .iter()
            .find(|e| e.key.as_deref() == Some(hidden_id))
            .unwrap_or_else(|| panic!("missing hidden row {hidden_id}"));
        let prefix = format!("{}/", row.path);
        assert!(
            !elements.iter().any(|e| e.path.starts_with(&prefix)),
            "hidden row {hidden_id} must render no child nodes"
        );
    }
}

#[test]
fn user_shell_messages_stay_visible_under_nothing_preset_and_expand_on_click_or_search() {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    s.messages = shell_fixture_messages();
    // Mirror the Nothing preset: agent bash/shell tools are hidden.
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "toolCallExpansionDefaults": {
                "preset": "nothing",
                "thinking": "hidden",
                "tools": { "bash": "hidden", "other": "hidden" }
            }
        }),
    );

    let mut rt = Runtime::new(
        s,
        |s, cx| rune_theme_codenomad::layout::render(cx, |_| render_messages(s)),
        (1100.0, 2400.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.02);

    let tree = rt.accessibility_json().to_string();
    // Agent bash tool call disappears under the Nothing preset.
    let agent_key = tools::tool_key("assistant-answer", "agent-shell-tool");
    assert!(rt.find(&format!("toggle-{agent_key}")).is_none());
    assert!(!tree.contains("git status --short"));

    // User-run shell messages stay visible with expandable cards.
    let elements = rt.elements();
    for id in ["shell-success", "shell-running", "shell-failed"] {
        let key = tools::tool_key(id, id);
        assert!(
            elements
                .iter()
                .any(|e| e.key.as_deref() == Some(key.as_str())),
            "user shell card {id} must stay visible"
        );
    }

    // Completed shell card starts collapsed when bash is hidden, and expands when toggled.
    let success_key = tools::tool_key("shell-success", "shell-success");
    assert!(!tree.contains("echo SHELL_MODE_FIXTURE_OK"));
    let (tx, ty) = rt.find(&format!("toggle-{success_key}")).unwrap();
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.02);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("echo SHELL_MODE_FIXTURE_OK")
    );

    // Search landing targets the shell card key and expands a collapsed shell card automatically.
    let running_key = tools::tool_key("shell-running", "shell-running");
    let hit = Hit {
        session: "ses_1".into(),
        message: "shell-running".into(),
        role: "shell".into(),
        part: 0,
        kind: SearchKind::Text,
        excerpt: "sleep 30".into(),
    };
    let search = SearchHit::new(&hit, "sleep 30", false);
    let running_row = rt
        .state
        .messages
        .iter()
        .find(|row| row.id == "shell-running")
        .unwrap();
    assert!(matches!(
        search.landing(&rt.state, &rt.state.messages, running_row, 0),
        Landing::Visible(ref key, 0) if key == &running_key
    ));
    rt.update(|s, _| {
        s.transcript_display.search_highlight = Some(search);
    });
    rt.frame(0.02);
    assert!(rt.accessibility_json().to_string().contains("$ sleep 30"));
}

#[test]
fn live_shell_sync_updates_running_command_to_completed_output() {
    let (tx, rx) = bounded(8);
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    s.incoming = Some(rx);
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "toolCallExpansionDefaults": {
                "tools": { "bash": "expanded" }
            }
        }),
    );

    // 1. Live SSE shell start triggers a sync carrying the running shell row.
    let running_row = crate::history::decode_message(&json!({
        "id": "shell-live",
        "type": "shell",
        "shellID": "shl_live",
        "command": "echo LIVE_SHELL_OUT",
        "status": "running",
        "time": { "created": 1000 }
    }))
    .unwrap();
    tx.try_send(Event::Sync(Page {
        rows: vec![running_row.into()],
        older: None,
        newer: None,
        running: false,
        user_file_references: false,
    }))
    .unwrap();
    assert!(crate::chat::events::poll_chat(&mut s, 8));

    let mut rt = Runtime::new(
        s,
        |s, cx| rune_theme_codenomad::layout::render(cx, |_| render_messages(s)),
        (1100.0, 900.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.02);
    let tree_running = rt.accessibility_json().to_string();
    assert!(tree_running.contains("$ echo LIVE_SHELL_OUT"));
    assert!(tree_running.contains("Running"));
    assert!(!tree_running.contains("LIVE_SHELL_OUT\n"));

    // 2. Live SSE shell end triggers a sync carrying the completed shell row with output.
    let completed_row = crate::history::decode_message(&json!({
        "id": "shell-live",
        "type": "shell",
        "shellID": "shl_live",
        "command": "echo LIVE_SHELL_OUT",
        "status": "exited",
        "exit": 0,
        "output": { "output": "LIVE_SHELL_OUT\n" },
        "time": { "created": 1000, "completed": 1150 }
    }))
    .unwrap();
    tx.try_send(Event::Sync(Page {
        rows: vec![completed_row.into()],
        older: None,
        newer: None,
        running: false,
        user_file_references: false,
    }))
    .unwrap();
    rt.update(|s, _| {
        assert!(crate::chat::events::poll_chat(s, 8));
    });
    rt.frame(0.02);
    let tree_done = rt.accessibility_json().to_string();
    assert!(tree_done.contains("$ echo LIVE_SHELL_OUT"));
    assert!(tree_done.contains("LIVE_SHELL_OUT"));
    assert!(tree_done.contains("Completed"));
    assert!(!tree_done.contains("Running"));
}

#[test]
fn an_oversized_message_shows_a_notice_between_the_others() {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    s.messages = [
        json!({ "id": "asked", "type": "user", "time": { "created": 1 }, "text": "Make it long." }),
        // The server's stand-in for a reply too large to serve.
        json!({ "id": "huge", "type": "assistant", "time": { "created": 2, "completed": 3 }, "tooLarge": true, "text": "" }),
        json!({ "id": "after", "type": "assistant", "time": { "created": 4, "completed": 5 },
            "content": [{ "type": "text", "text": "Still here." }] }),
    ]
    .into_iter()
    .map(|row| crate::history::decode_message(&row).unwrap().into())
    .collect();
    let mut rt = Runtime::new(
        s,
        |s, cx| rune_theme_codenomad::layout::render(cx, |_| render_messages(s)),
        (1100.0, 800.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.02);

    let tree = rt.accessibility_json().to_string();
    let at = |text: &str| tree.find(text).unwrap_or_else(|| panic!("missing {text}"));
    assert!(at("Make it long.") < at("Content too large to display."));
    assert!(at("Content too large to display.") < at("Still here."));
}
