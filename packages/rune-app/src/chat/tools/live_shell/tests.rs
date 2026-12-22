use super::*;
use crate::{
    chat::actions::Display,
    content::apply_tool_event,
    files::test_http::{Http, settle_until, wake_signal},
    strings::with_locale,
};
use rune::{Env, Runtime};
use serde_json::json;

fn tool_runtime(state: State) -> Runtime<State> {
    Runtime::new(
        state,
        |s, _| {
            with_locale("en", || {
                rune::col().children(s.messages.iter().flat_map(|row| {
                    row.parts.iter().filter_map(|part| {
                        let Part::Tool(tool) = part else {
                            return None;
                        };
                        Some(super::super::view(s, &row.id, tool, false))
                    })
                }))
            })
        },
        (1000.0, 900.0),
        Env::new(false, 1.0),
    )
}

#[test]
fn running_shell_streams_live_output_from_shell_id_and_replaces_without_duplicate_on_completion() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_live".into();
        backend.session_directory = Some("/repo".into());

        let (wake, notify) = wake_signal();
        let mut s = crate::init();
        s.wake = wake;
        s.phase = Phase::Streaming;
        s.transcript_display.pictures.bind(backend);
        crate::settings::fixture_transcript(
            &mut s,
            json!({"toolCallExpansionDefaults":{"tools":{"bash":"expanded"}}}),
        );
        apply_tool_event(
            &mut s.messages,
            Some("m1"),
            "session.tool.input.started",
            &json!({"id":"b1","name":"bash"}),
            Some(10),
        );
        apply_tool_event(
            &mut s.messages,
            Some("m1"),
            "session.tool.called",
            &json!({"id":"b1","input":{"command":"cargo test"}}),
            Some(11),
        );
        apply_tool_event(
            &mut s.messages,
            Some("m1"),
            "session.tool.progress",
            &json!({"id":"b1","metadata":{"shellID":"sh_42"}}),
            Some(12),
        );

        let key = tool_key("m1", "b1");
        let mut rt = tool_runtime(s);
        rt.frame(0.0);
        rt.frame(0.0);
        rt.update(|s, tx| {
            let _ = Display::poll(s, false, 0.0, tx);
        });

        let req1 = http.accept().await;
        assert!(
            req1.header.starts_with(
                "GET /workspaces/owned/instance/api/shell/sh_42/output?location%5Bdirectory%5D=%2Frepo&cursor=0&limit=131072 "
            ),
            "{}",
            req1.header
        );
        req1.reply(
            200,
            json!({"data":{"output":"LIVE_STEP_ONE\n","cursor":14,"size":14,"truncated":false}}),
        )
        .await;

        settle_until(&notify, "first live shell chunk", || {
            rt.update(|s, tx| {
                let _ = Display::poll(s, false, 0.1, tx);
            });
            rt.state
                .transcript_display
                .live_shells
                .text(&key)
                .is_some_and(|out| out.contains("LIVE_STEP_ONE"))
        })
        .await;
        rt.frame(0.1);

        let tree1 = rt.accessibility_json().to_string();
        assert!(tree1.contains("$ cargo test"), "{tree1}");
        let live_count = tree1.matches("LIVE_STEP_ONE").count();
        assert!(live_count >= 1, "{tree1}");
        assert!(rt.state.transcript_display.live_shells.retained_bytes() > 0);
        // Never write fetched live text back into Tool.
        let Part::Tool(running_tool) = &rt.state.messages[0].parts[0] else {
            panic!("tool part");
        };
        assert!(running_tool.output.is_empty());
        assert!(running_tool.metadata.get("output").is_none());

        // Second poll after 1s advances from cursor 14.
        rt.update(|s, tx| {
            let _ = Display::poll(s, false, 1.2, tx);
        });
        let req2 = http.accept().await;
        assert!(req2.header.contains("cursor=14"), "{}", req2.header);
        req2.reply(
            200,
            json!({"data":{"output":"LIVE_STEP_TWO\n","cursor":28,"size":28,"truncated":false}}),
        )
        .await;

        settle_until(&notify, "second live shell chunk", || {
            rt.update(|s, tx| {
                let _ = Display::poll(s, false, 1.3, tx);
            });
            rt.state
                .transcript_display
                .live_shells
                .text(&key)
                .is_some_and(|out| out.contains("LIVE_STEP_TWO"))
        })
        .await;
        rt.frame(1.3);
        let tree2 = rt.accessibility_json().to_string();
        assert!(
            tree2.contains("LIVE_STEP_ONE") && tree2.contains("LIVE_STEP_TWO"),
            "{tree2}"
        );

        // Terminal event with empty output pending HTTP backfill (`Fit::Settled`):
        // stop reads immediately and keep the last live text without an empty flash.
        rt.update(|s, _| {
            apply_tool_event(
                &mut s.messages,
                Some("m1"),
                "session.tool.success",
                &json!({"id":"b1"}),
                Some(20),
            );
        });
        rt.frame(3.0);
        rt.update(|s, tx| {
            let _ = Display::poll(s, false, 3.1, tx);
        });
        rt.frame(3.2);
        let settled_tree = rt.accessibility_json().to_string();
        assert!(
            settled_tree.contains("LIVE_STEP_ONE") && settled_tree.contains("LIVE_STEP_TWO"),
            "{settled_tree}"
        );
        assert!(rt.wake_deadline().is_none());
        http.quiet().await;

        // Authoritative final output replaces live text in one frame with no duplicate.
        rt.update(|s, tx| {
            s.messages[0] = crate::history::decode_message(&json!({
                "type":"assistant","id":"m1","time":{"completed":25},"content":[
                    {"type":"tool","id":"b1","name":"bash","time":{"ran":10,"completed":20},
                     "state":{"status":"completed","input":{"command":"cargo test"},
                              "content":[{"type":"text","text":"LIVE_STEP_ONE\nLIVE_STEP_TWO\nFINAL_DONE\n"}]}}
                ]
            }))
            .unwrap()
            .into();
            s.transcript_display
                .live_shells
                .reconcile_authoritative(&s.messages);
            let _ = Display::poll(s, false, 3.3, tx);
        });
        rt.frame(3.4);
        let final_tree = rt.accessibility_json().to_string();
        assert!(final_tree.contains("FINAL_DONE"), "{final_tree}");
        assert_eq!(
            final_tree.matches("LIVE_STEP_ONE").count(),
            live_count,
            "final output must replace live text without duplicating it: {final_tree}"
        );
        assert!(rt.state.transcript_display.live_shells.text(&key).is_none());
        assert_eq!(rt.state.transcript_display.live_shells.retained_bytes(), 0);
        assert!(rt.wake_deadline().is_none());
        http.quiet().await;
    });
}

#[test]
fn collapse_and_unavailable_route_stop_live_shell_reads_silently() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_col".into();
        backend.session_directory = Some("/repo".into());

        let (wake, notify) = wake_signal();
        let mut s = crate::init();
        s.wake = wake;
        s.phase = Phase::Streaming;
        s.transcript_display.pictures.bind(backend);
        crate::settings::fixture_transcript(
            &mut s,
            json!({"toolCallExpansionDefaults":{"tools":{"bash":"expanded"}}}),
        );
        apply_tool_event(
            &mut s.messages,
            Some("m1"),
            "session.tool.input.started",
            &json!({"id":"b1","name":"bash"}),
            Some(10),
        );
        apply_tool_event(
            &mut s.messages,
            Some("m1"),
            "session.tool.called",
            &json!({"id":"b1","input":{"command":"sleep 30"}}),
            Some(11),
        );
        apply_tool_event(
            &mut s.messages,
            Some("m1"),
            "session.tool.progress",
            &json!({"id":"b1","metadata":{"shellID":"sh_col"}}),
            Some(12),
        );

        let key = tool_key("m1", "b1");
        let mut rt = tool_runtime(s);
        rt.frame(0.0);
        rt.frame(0.0);
        rt.update(|s, tx| {
            let _ = Display::poll(s, false, 0.0, tx);
        });

        let req1 = http.accept().await;
        assert!(
            req1.header.contains("/shell/sh_col/output"),
            "{}",
            req1.header
        );
        req1.reply(
            200,
            json!({"data":{"output":"FIRST_LINE\n","cursor":11,"size":11,"truncated":false}}),
        )
        .await;

        settle_until(&notify, "initial live chunk before collapse", || {
            rt.update(|s, tx| {
                let _ = Display::poll(s, false, 0.1, tx);
            });
            rt.state
                .transcript_display
                .live_shells
                .text(&key)
                .is_some_and(|out| out.contains("FIRST_LINE"))
        })
        .await;
        rt.frame(0.1);
        assert!(rt.accessibility_json().to_string().contains("FIRST_LINE"));

        // Collapsing the card cancels reads immediately and sends no further requests.
        rt.update(|s, _| Display::set_expanded(s, &key, false));
        rt.frame(0.2);
        rt.update(|s, tx| {
            let _ = Display::poll(s, false, 2.5, tx);
        });
        assert!(
            rt.state
                .transcript_display
                .live_shells
                .entries
                .iter()
                .all(|e| e.read.is_none())
        );
        http.quiet().await;

        // Re-expanding resumes from cursor 11; a 404 stops reads permanently and silently.
        rt.update(|s, _| Display::set_expanded(s, &key, true));
        rt.frame(3.0);
        rt.update(|s, tx| {
            let _ = Display::poll(s, false, 3.0, tx);
        });
        let req2 = http.accept().await;
        assert!(req2.header.contains("cursor=11"), "{}", req2.header);
        req2.reply(404, json!({"error":"Not found"})).await;

        settle_until(&notify, "404 live shell stop", || {
            rt.update(|s, tx| {
                let _ = Display::poll(s, false, 3.1, tx);
            });
            rt.state
                .transcript_display
                .live_shells
                .entries
                .iter()
                .any(|e| e.key == key && e.unavailable)
        })
        .await;
        rt.frame(3.1);
        rt.update(|s, tx| {
            let _ = Display::poll(s, false, 10.0, tx);
        });
        assert!(
            rt.state
                .transcript_display
                .live_shells
                .entries
                .iter()
                .all(|e| e.read.is_none())
        );
        assert!(rt.accessibility_json().to_string().contains("$ sleep 30"));
        http.quiet().await;
    });
}

#[test]
fn output_over_the_display_limit_keeps_the_newest_line_visible() {
    let mut s = crate::init();
    s.phase = Phase::Streaming;
    crate::settings::fixture_transcript(
        &mut s,
        json!({"toolCallExpansionDefaults":{"tools":{"bash":"expanded"}}}),
    );
    for (kind, data) in [
        ("input.started", json!({"id":"b1","name":"bash"})),
        (
            "called",
            json!({"id":"b1","input":{"command":"cargo test"}}),
        ),
        (
            "progress",
            json!({"id":"b1","metadata":{"shellID":"sh_42"}}),
        ),
    ] {
        apply_tool_event(
            &mut s.messages,
            Some("m1"),
            &format!("session.tool.{kind}"),
            &data,
            Some(10),
        );
    }
    s.transcript_display.live_shells.entries.push_back(Entry {
        key: tool_key("m1", "b1"),
        shell_id: "sh_42".into(),
        output: format!("{}LATE_MARK\n", "an ordinary line of output\n".repeat(460)),
        ..Entry::default()
    });
    let mut rt = tool_runtime(s);
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("$ cargo test") && tree.contains("LATE_MARK"));
}
