mod body;
mod chrome;
mod output_section;

pub(in crate::chat) use chrome::reveal_header_actions_global;

use super::format::{header_parts, input_json, output, string};
use super::{Display, Tool, edit, shell, task, tool_key};
use crate::chat::{document, message_actions, search_hit, tool_diff, tool_patch};
use crate::{
    State,
    settings::{self, TranscriptRow},
    strings::locale,
};
use rune::El;
use rune_theme_codenomad::{markdown, timeline::search::Query};
use std::sync::Arc;

impl Display {
    pub(crate) fn resident_tool_preview(
        s: &State,
        row: &crate::Message,
        ordinal: u64,
    ) -> Option<crate::timeline::ToolPreview> {
        use crate::content::Part;
        use crate::timeline::ToolPreview;
        const PREVIEW_UNITS: usize = 4096;

        if row.role == "shell" && ordinal == 0 {
            let found = row.parts.iter().find_map(|part| match part {
                Part::Shell(sh) => Some(sh.as_ref()),
                _ => None,
            });
            let fallback;
            let sh = if let Some(sh) = found {
                sh
            } else {
                fallback = shell::fallback_from_message(row)?;
                &fallback
            };
            let detail = (!sh.command.trim().is_empty())
                .then(|| sh.command.trim().chars().take(250).collect());
            let body = sh
                .output
                .as_deref()
                .filter(|out| !out.trim().is_empty())
                .map(|out| document::prefix_only(out, PREVIEW_UNITS).to_owned())
                .or_else(|| shell::failure_notice(sh))
                .unwrap_or_default();
            return Some(ToolPreview::Tool {
                name: "shell".into(),
                detail,
                body,
                fenced_lang: None,
            });
        }
        let block = crate::chat::anchors::blocks(row, 0, true)
            .into_iter()
            .find(|b| b.marker.tool_name.is_some() && b.marker.ordinal == ordinal)?;
        let Some(Part::Tool(call)) = row.parts.get(block.part?) else {
            return None;
        };
        if task::is_subagent_name(&call.name) {
            let (agent, prompt, out) = Display::subagent_preview(s, &row.id, call)?;
            return Some(ToolPreview::Subagent {
                agent,
                prompt: document::prefix_only(prompt, PREVIEW_UNITS).to_owned(),
                output: document::prefix_only(out, PREVIEW_UNITS).to_owned(),
            });
        }
        let (name, detail) = body::title(call);
        let trimmed = call.name.trim();
        let canon = match trimmed.as_bytes().get(..9) {
            Some(prefix) if prefix.eq_ignore_ascii_case(b"opencode_") => &trimmed[9..],
            _ => trimmed,
        };
        let is_apply_patch = super::apply_patch::handles(call)
            || canon.eq_ignore_ascii_case("apply_patch")
            || (canon.eq_ignore_ascii_case("patch") && super::apply_patch::files(call).len() > 1);
        let (body, fenced_lang) = if call.status == "error" && !call.error.trim().is_empty() {
            (
                document::prefix_only(&call.error, PREVIEW_UNITS).to_owned(),
                None,
            )
        } else if (canon.eq_ignore_ascii_case("edit") || canon.eq_ignore_ascii_case("patch"))
            && !is_apply_patch
        {
            let out = edit::output(call, "");
            let lang = document::prefix_only(out, PREVIEW_UNITS)
                .lines()
                .any(tool_diff::is_hunk)
                .then_some("diff");
            (document::prefix_only(out, PREVIEW_UNITS).to_owned(), lang)
        } else if is_apply_patch {
            let files = super::apply_patch::files(call);
            let mut summary = String::new();
            let mut snippet = None;
            for file in files.iter().take(8) {
                let path = string(file, &["file", "relativePath", "filePath", "path"]);
                if !path.trim().is_empty() {
                    if !summary.is_empty() {
                        summary.push('\n');
                    }
                    summary.push_str("- ");
                    summary.push_str(path.trim());
                }
                if snippet.is_none() {
                    let diff = super::apply_patch::patch(file);
                    if !diff.trim().is_empty() {
                        snippet = Some(diff);
                    }
                }
            }
            if let Some(diff) = snippet {
                let body = if !summary.is_empty() {
                    let remain = PREVIEW_UNITS.saturating_sub(summary.encode_utf16().count() + 2);
                    let fenced = crate::timeline::format_preview_diff(diff, remain);
                    if fenced.is_empty() {
                        summary
                    } else {
                        format!("{summary}\n\n{fenced}")
                    }
                } else {
                    return Some(ToolPreview::Tool {
                        name,
                        detail,
                        body: document::prefix_only(diff, PREVIEW_UNITS).to_owned(),
                        fenced_lang: Some("diff"),
                    });
                };
                (body, None)
            } else if !summary.is_empty() {
                (
                    document::prefix_only(&summary, PREVIEW_UNITS).to_owned(),
                    None,
                )
            } else {
                (
                    document::prefix_only(&call.output, PREVIEW_UNITS).to_owned(),
                    None,
                )
            }
        } else if (canon.eq_ignore_ascii_case("bash") || canon.eq_ignore_ascii_case("shell"))
            && !shell::native_output(call).trim().is_empty()
        {
            (
                document::prefix_only(shell::native_output(call), PREVIEW_UNITS).to_owned(),
                None,
            )
        } else if !call.output.trim().is_empty() {
            (
                document::prefix_only(&call.output, PREVIEW_UNITS).to_owned(),
                None,
            )
        } else if canon.eq_ignore_ascii_case("execute")
            && let Some(code) = call.input["code"].as_str().filter(|c| !c.trim().is_empty())
        {
            (
                document::prefix_only(code, PREVIEW_UNITS).to_owned(),
                Some("javascript"),
            )
        } else {
            (String::new(), None)
        };
        Some(ToolPreview::Tool {
            name,
            detail,
            body,
            fenced_lang,
        })
    }
}

pub(in crate::chat) fn view(s: &State, message: &str, tool: &Arc<Tool>, touch: bool) -> El {
    let key = tool_key(message, &tool.id);
    if matches!(
        tool.name.as_str(),
        "apply_patch" | "execute" | "question" | "skill"
    ) || super::apply_patch::handles(tool)
        || task::is_task(tool)
        || !tool.pictures.is_empty()
    {
        return render(s, message, tool, &key, touch).key(key);
    }
    if matches!(tool.name.as_str(), "edit" | "patch") {
        let mut parts = [""; 4];
        output(tool, &mut parts);
        if tool_diff::candidate(tool, parts[0]) {
            // DiffView has live selection, modes and a virtual list of its own.
            return render(s, message, tool, &key, touch).key(key);
        }
    }
    let display = &s.transcript_display;
    let reveal_actions = chrome::reveal_header_actions(s, &key, touch);
    let patch_steps = is_patch(tool).then(|| {
        std::array::from_fn::<_, { tool_patch::FILE_LIMIT }, _>(|index| {
            display.steps(&format!("{key}-patch-{index}"))
        })
    });
    let live_tick = (tool.status == "running" && tool.started.is_some() && tool.ended.is_none())
        .then(|| (display.tool_clock.epoch(), display.tool_clock.generation()));
    let live_shell = super::shell::matches(tool)
        .then(|| display.live_shells.card_version(&key))
        .flatten();
    let message_completed = s
        .messages
        .iter()
        .rev()
        .any(|row| row.id == message && row.completed);
    let deleting = tool.part_index.is_some()
        && message_actions::has_backend(s)
        && s.transcript_display
            .messages
            .pruning_target(&message_actions::tool_target(message, &tool.id));
    let stamp = (
        Arc::as_ptr(tool) as usize,
        std::rc::Rc::as_ptr(&s.input_scope) as usize,
        locale(),
        live_tick,
        live_shell,
        [
            message_completed,
            reveal_actions,
            message_actions::has_backend(s),
            message_actions::show_delete_parts(s),
            message_actions::can_delete_parts(s),
            deleting,
            display.search_revealed(&key),
        ],
        display
            .search_highlight
            .as_ref()
            .filter(|hit| hit.message == message),
        patch_steps,
        tool.metadata["diagnostics"]
            .is_object()
            .then(|| display.revealed_revision()),
        [
            settings::transcript_mode(s, TranscriptRow::tool(&tool.name)),
            settings::transcript_mode(s, TranscriptRow::Inputs),
            settings::transcript_mode(s, TranscriptRow::Diagnostics),
        ],
        [
            "",
            "-tool_input",
            "-tool_input_vis",
            "-tool_output",
            "-tool_output_section",
            "-wrap",
            "-error",
            "-diagnostics",
        ]
        .map(|suffix| {
            let section = format!("{key}{suffix}");
            (
                display.expanded(&section, false),
                display.expanded(&section, true),
                display.toggled(&section),
                display.steps(&section),
            )
        }),
    );
    markdown::hold_frame(key.clone(), stamp, || render(s, message, tool, &key, touch)).key(key)
}

pub(in crate::chat) fn view_shell(
    s: &State,
    message: &str,
    shell: &Arc<crate::content::Shell>,
    touch: bool,
) -> El {
    let key = tool_key(message, message);
    let display = &s.transcript_display;
    let reveal_actions = chrome::reveal_header_actions(s, &key, touch);
    let live_tick =
        (shell.status == "running" && shell.created.is_some() && shell.completed.is_none())
            .then(|| (display.tool_clock.epoch(), display.tool_clock.generation()));
    let stamp = (
        Arc::as_ptr(shell) as usize,
        std::rc::Rc::as_ptr(&s.input_scope) as usize,
        locale(),
        live_tick,
        [reveal_actions, display.search_revealed(&key)],
        display
            .search_highlight
            .as_ref()
            .filter(|hit| hit.message == message),
        [
            settings::transcript_mode(s, TranscriptRow::tool("shell")),
            settings::transcript_mode(s, TranscriptRow::Inputs),
        ],
        [
            "",
            "-tool_input",
            "-tool_input_vis",
            "-tool_output",
            "-tool_output_section",
            "-wrap",
            "-error",
        ]
        .map(|suffix| {
            let section = format!("{key}{suffix}");
            (
                display.expanded(&section, false),
                display.expanded(&section, true),
                display.toggled(&section),
                display.steps(&section),
            )
        }),
    );
    markdown::hold_frame(key.clone(), stamp, || {
        let tool = Arc::new(shell.as_tool(message, super::shell::failure_notice(shell)));
        let mut budget = super::children::STEP_LIMIT * 3;
        body::render_user_shell(s, message, &tool, &key, &mut budget, touch)
    })
    .key(key)
}

pub(in crate::chat) fn view_shell_fallback(
    s: &State,
    message: &str,
    shell: &crate::content::Shell,
    touch: bool,
) -> El {
    let key = tool_key(message, message);
    let tool = Arc::new(shell.as_tool(message, super::shell::failure_notice(shell)));
    let mut budget = super::children::STEP_LIMIT * 3;
    body::render_user_shell(s, message, &tool, &key, &mut budget, touch).key(key)
}

fn is_patch(tool: &Tool) -> bool {
    matches!(tool.name.as_str(), "apply_patch" | "patch")
}

fn tool_query<'a>(s: &'a State, message: &str, tool: &Tool) -> Option<Query<'a>> {
    search_hit::query(
        s,
        message,
        codenomad_client::search::Kind::Tool,
        tool.part_index,
    )
}

pub(super) fn nested_card_expanded(s: &State, owner: &str, tool: &Tool, key: &str) -> bool {
    tool_query(s, owner, tool).is_some_and(|q| q.active)
        || s.transcript_display.expanded(key, false)
}

fn has_tool_input(tool: &Tool) -> bool {
    match &tool.input {
        serde_json::Value::Null => false,
        serde_json::Value::String(s) => !s.is_empty(),
        serde_json::Value::Object(map) => !map.is_empty(),
        serde_json::Value::Array(arr) => !arr.is_empty(),
        _ => true,
    }
}

pub(super) fn collapsed_header_unchanged(
    s: &State,
    message: &str,
    old: &Tool,
    next: &Tool,
) -> bool {
    if matches!(
        next.name.as_str(),
        "apply_patch" | "patch" | "execute" | "question" | "skill" | "todowrite"
    ) || task::is_task(next)
        || tool_query(s, message, next).is_some_and(|query| query.active)
        || s.transcript_display.expanded(
            &tool_key(message, &next.id),
            next.status == "error"
                || settings::transcript_mode(s, TranscriptRow::tool(&next.name)) == "expanded",
        )
        || !old.metadata["diagnostics"].is_null()
        || !next.metadata["diagnostics"].is_null()
    {
        return false;
    }
    fn copyable(tool: &Tool) -> bool {
        if matches!(tool.status.as_str(), "pending" | "streaming") {
            return false;
        }
        let mut parts = [""; 4];
        output(tool, &mut parts);
        super::format::structured_output(tool).is_some()
            || parts.iter().any(|part| !part.trim().is_empty())
    }
    header_parts(old) == header_parts(next)
        && has_tool_input(old) == has_tool_input(next)
        && copyable(old) == copyable(next)
}

pub(in crate::chat) fn match_hidden_by_inputs(
    s: &State,
    message: &str,
    tool: &Arc<Tool>,
    query: Query<'_>,
) -> bool {
    let key = tool_key(message, &tool.id);
    if settings::transcript_mode(s, TranscriptRow::Inputs) != "hidden"
        || !has_tool_input(tool)
        || s.transcript_display
            .expanded(&format!("{key}-tool_input"), false)
    {
        return false;
    }
    if !tool
        .input
        .as_str()
        .map(std::borrow::Cow::Borrowed)
        .or_else(|| {
            input_json(&tool.input, document::search_limit(Some(query)), true)
                .map(std::borrow::Cow::Owned)
        })
        .is_some_and(|input| query.matches(&input))
    {
        return false;
    }
    // Use the actual output renderer: shell commands, patches and errors can expose the same hit.
    let claimed = std::cell::Cell::new(false);
    let mut budget = super::children::STEP_LIMIT;
    let _ = body::render_body(
        s,
        message,
        tool,
        &key,
        &[],
        &mut budget,
        Some(Query {
            claimed: Some(&claimed),
            ..query
        }),
        true,
        false,
        false,
    );
    !claimed.get()
}

pub(super) fn render(s: &State, message: &str, tool: &Arc<Tool>, key: &str, touch: bool) -> El {
    let mut budget = super::children::STEP_LIMIT * 3;
    body::render_nested_with_touch(s, message, tool, key, &[], &mut budget, touch)
}

pub(super) fn render_nested(
    s: &State,
    message: &str,
    tool: &Arc<Tool>,
    key: &str,
    ancestors: &[&str],
    budget: &mut usize,
    touch: bool,
) -> El {
    body::render_nested_with_touch(s, message, tool, key, ancestors, budget, touch)
}

#[cfg(test)]
static TEST_DIFF_CANDIDATE_ACTIVE: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static TEST_DIFF_CANDIDATE_COUNTERS: std::sync::Mutex<Vec<(std::thread::ThreadId, usize)>> =
    std::sync::Mutex::new(Vec::new());

fn check_diff_candidate(tool: &Tool, output: &str) -> bool {
    #[cfg(test)]
    if TEST_DIFF_CANDIDATE_ACTIVE.load(std::sync::atomic::Ordering::Relaxed) > 0 {
        let me = std::thread::current().id();
        let mut slots = TEST_DIFF_CANDIDATE_COUNTERS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(slot) = slots.iter_mut().find(|slot| slot.0 == me) {
            slot.1 += 1;
        }
    }
    tool_diff::candidate(tool, output)
}

#[cfg(test)]
fn with_diff_candidate_count<T>(f: impl FnOnce() -> T) -> (T, usize) {
    use std::sync::atomic::Ordering;
    let me = std::thread::current().id();
    {
        let mut slots = TEST_DIFF_CANDIDATE_COUNTERS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        slots.retain(|slot| slot.0 != me);
        slots.push((me, 0));
    }
    TEST_DIFF_CANDIDATE_ACTIVE.fetch_add(1, Ordering::Relaxed);
    struct Reset(std::thread::ThreadId);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_DIFF_CANDIDATE_ACTIVE.fetch_sub(1, Ordering::Relaxed);
            let mut slots = TEST_DIFF_CANDIDATE_COUNTERS
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            slots.retain(|slot| slot.0 != self.0);
        }
    }
    let guard = Reset(me);
    let out = f();
    let count = {
        let slots = TEST_DIFF_CANDIDATE_COUNTERS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        slots
            .iter()
            .find(|slot| slot.0 == me)
            .map_or(0, |slot| slot.1)
    };
    drop(guard);
    (out, count)
}

#[cfg(test)]
#[test]
fn collapsed_edit_card_skips_diff_candidate_scan() {
    use crate::chat::actions::Display;
    let mut s = crate::init();
    crate::settings::fixture_transcript(
        &mut s,
        serde_json::json!({
            "toolCallExpansionDefaults": {
                "tools": { "edit": "collapsed" }
            }
        }),
    );
    let patch = "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,3 +1,3 @@\n fn f() {\n-    let old = 1;\n+    let next = 2;\n }\n";
    let msg: crate::history::Row = crate::history::decode_message(&serde_json::json!({
        "id": "m-diff",
        "type": "assistant",
        "time": {"created": 1, "completed": 2},
        "content": [{
            "type": "tool",
            "id": "edit-1",
            "name": "edit",
            "state": {
                "status": "completed",
                "input": {"filePath": "src/lib.rs"},
                "content": [{"type": "text", "text": "ok"}],
                "metadata": {"diff": patch}
            }
        }]
    }))
    .expect("edit message")
    .into();
    let tool = match &msg.parts[0] {
        crate::content::Part::Tool(tool) => tool,
        _ => panic!("expected tool part"),
    };
    let (_, collapsed_scans) = with_diff_candidate_count(|| {
        crate::strings::with_locale("en", || view(&s, &msg.id, tool, false))
    });
    assert_eq!(
        collapsed_scans, 0,
        "collapsed edit card must not run diff candidate scanning"
    );

    let key = tool_key(&msg.id, &tool.id);
    Display::set_expanded(&mut s, &key, true);
    let (_, expanded_scans) = with_diff_candidate_count(|| {
        crate::strings::with_locale("en", || view(&s, &msg.id, tool, false))
    });
    assert!(
        expanded_scans >= 1,
        "expanded edit card must evaluate diff candidate scanning"
    );
}

#[cfg(test)]
mod card_chrome_tests;
#[cfg(test)]
mod tests;
