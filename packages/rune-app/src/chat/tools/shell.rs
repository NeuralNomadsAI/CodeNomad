use super::{Tool, string};
use crate::strings::{locale, t};
use rune_theme_codenomad::catalogue;

pub(super) fn failure_notice(shell: &crate::content::Shell) -> Option<String> {
    match shell.status.as_str() {
        "killed" => Some(t("messageBlock.shell.cancelled").into()),
        "timeout" => Some(t("messageBlock.shell.timeout").into()),
        "exited" => shell.exit.filter(|&code| code != 0).map(|code| {
            catalogue::format(
                locale(),
                "messageBlock.shell.exitCode",
                &[("code", &code.to_string())],
            )
        }),
        _ => None,
    }
}

pub(in crate::chat) fn fallback_from_message(m: &crate::Message) -> Option<crate::content::Shell> {
    if m.role != "shell" || m.body.trim().is_empty() {
        return None;
    }
    let (command, output) = if let Some(rest) = m.body.strip_prefix("$ ") {
        match rest.split_once('\n') {
            Some((cmd, out)) => (cmd.to_owned(), Some(out.to_owned())),
            None => (rest.to_owned(), None),
        }
    } else {
        (m.body.clone(), None)
    };
    Some(crate::content::Shell {
        command,
        status: if m.completed { "exited" } else { "running" }.into(),
        exit: m.completed.then_some(0),
        output,
        created: None,
        completed: None,
    })
}

pub(super) fn summary(tool: &Tool) -> &str {
    string(&tool.input, &["description"])
}

pub(super) fn detail(tool: &Tool, title: &mut String) {
    if let Some(timeout) = tool.input["timeout"]
        .as_number()
        .filter(|n| n.as_f64().is_some_and(|v| v > 0.0))
    {
        title.push_str(" · ");
        title.push_str(&catalogue::format(
            locale(),
            "toolCall.renderer.bash.title.timeout",
            &[("timeout", &format!("{timeout}ms"))],
        ));
    }
}

pub(super) fn matches(tool: &Tool) -> bool {
    matches!(tool.name.as_str(), "bash" | "shell")
}

pub(super) fn interrupted(tool: &Tool) -> Option<(&str, &str)> {
    if !matches(tool) || tool.status != "error" || tool.metadata["interrupted"] != true {
        return None;
    }
    let notice = tool.metadata["notice"]
        .as_str()
        .filter(|notice| !notice.is_empty())?;
    let output = tool.error.strip_suffix(notice)?;
    Some((output.strip_suffix("\n\n").unwrap_or(output), notice))
}

pub(super) fn shell_id(tool: &Tool) -> Option<&str> {
    tool.metadata["shellID"]
        .as_str()
        .map(str::trim)
        .filter(|id| codenomad_client::history::valid_id(id))
}

pub(super) fn native_output(tool: &Tool) -> &str {
    interrupted(tool).map_or_else(
        || match tool.status.as_str() {
            "completed" => tool.output.as_str(),
            "running" | "error" => string(&tool.metadata, &["output"]),
            _ => "",
        },
        |(output, _)| output,
    )
}

pub(super) fn output_with_live<'a>(tool: &'a Tool, live: Option<&'a str>) -> [&'a str; 4] {
    let command = string(&tool.input, &["command"]);
    let native = native_output(tool);
    let output = if native.is_empty() {
        live.unwrap_or("")
    } else {
        native
    };
    [
        if command.is_empty() { "" } else { "$ " },
        command,
        if command.is_empty() || output.is_empty() {
            ""
        } else {
            "\n"
        },
        output,
    ]
}

pub(super) fn output(tool: &Tool) -> [&str; 4] {
    output_with_live(tool, None)
}

#[cfg(test)]
#[test]
fn running_bash_persists_ansi_state_across_incremental_progress_updates() {
    use crate::content::apply_tool_event;
    use rune::{Env, Runtime};
    use serde_json::json;

    let mut s = crate::init();
    s.phase = crate::Phase::Streaming;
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
        &json!({"id":"b1","metadata":{"output":"\u{1b}[32mPASS \u{1b}[31"}}),
        Some(12),
    );

    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (1000.0, 900.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.02);
    let tree1 = rt.accessibility_json().to_string();
    assert!(tree1.contains("$ cargo test"));
    assert!(tree1.contains("PASS"));
    assert!(
        !tree1.contains("[31"),
        "incomplete trailing SGR must stay buffered while streaming"
    );

    // Append second chunk finishing the SGR escape and adding styled text.
    apply_tool_event(
        &mut rt.state.messages,
        Some("m1"),
        "session.tool.progress",
        &json!({"id":"b1","metadata":{"output":"\u{1b}[32mPASS \u{1b}[31mWARN\u{1b}[0m ok"}}),
        Some(13),
    );
    rt.frame(0.02);
    let tree2 = rt.accessibility_json().to_string();
    assert!(tree2.contains("PASS WARN ok"));
    assert!(!tree2.contains("[31m"));
}

#[cfg(test)]
#[test]
fn failure_notice_localizes_killed_timeout_and_nonzero_exit_only() {
    use crate::content::Shell;
    crate::strings::with_locale("en", || {
        let shell = |status: &str, exit: Option<i64>| Shell {
            command: "cmd".into(),
            status: status.into(),
            exit,
            output: None,
            created: None,
            completed: None,
        };
        assert_eq!(
            failure_notice(&shell("killed", None)).as_deref(),
            Some("Command cancelled")
        );
        assert_eq!(
            failure_notice(&shell("timeout", None)).as_deref(),
            Some("Command timed out")
        );
        assert_eq!(
            failure_notice(&shell("exited", Some(2))).as_deref(),
            Some("Command exited with code 2")
        );
        assert_eq!(failure_notice(&shell("exited", Some(0))), None);
        assert_eq!(failure_notice(&shell("exited", None)), None);
        assert_eq!(failure_notice(&shell("running", None)), None);
    });
}
