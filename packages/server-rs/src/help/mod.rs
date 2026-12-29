//! `tools.codenomad.help`: CodeNomad's notes, read on demand. The instruction entries written into a conversation
//! only point here.
use serde_json::Value;

const DEFINITION: &str = include_str!("tool.json");
const INVALID: &str = "Unknown help topic. Use topic: browser or worktrees.";

const WORKTREES: &str = concat!(
    "CodeNomad treats the opened repository and its Git worktrees as one project. A session's location is its execution directory; creating a branch or worktree never moves it.\n\n",
    "Asking to continue this conversation's task in a worktree authorizes moving it unless told to keep the current location. For one-off commands/tests elsewhere, use absolute paths and workdir, not session_move. Follow instructions in the files you edit.\n\n",
    "Never move a session just to fix UI classification, and never relocate a child independently (moving cascades to same-location children; CodeNomad's UI moves split families). Use the destination's exact directory spelling; do not infer attachment from the last tool directory. An explicit attachment change becomes the new choice to preserve.\n\n",
    "Default worktree parent: local main checkout's .codenomad/worktrees (not nested under a linked checkout). Branch from current HEAD unless told otherwise; uncommitted changes stay in the original worktree. Never force or reset to bypass Git's branch-in-use refusal.\n\n",
    "Prefer native worktree tools (from a detached checkout, switch to or create the named branch without resetting). With raw Git, create an ordinary registered linked worktree, exclude .codenomad/worktrees via Git's resolved info/exclude, and report exact directory and branch. CodeNomad discovers registered worktrees either way.",
);

pub fn tool_definition() -> Value {
    serde_json::from_str(DEFINITION).expect("the shared tool definition")
}

/// The full text of the asked topic.
pub fn tool_call(input: &Value) -> Result<String, String> {
    match input["topic"].as_str() {
        Some("browser") => Ok(crate::session_instructions::GUIDE.full.clone()),
        Some("worktrees") => Ok(WORKTREES.to_owned()),
        _ => Err(INVALID.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn each_listed_topic_answers_and_an_unknown_one_is_refused() {
        let definition = super::tool_definition();
        let topics = definition["inputSchema"]["properties"]["topic"]["enum"].as_array().unwrap();
        assert_eq!(topics.len(), 2);
        for topic in topics {
            let text = super::tool_call(&json!({ "topic": topic })).unwrap();
            assert!(!text.is_empty(), "{topic}");
        }
        for input in [json!({ "topic": "voice" }), json!({})] {
            assert!(super::tool_call(&input).is_err(), "{input}");
        }
    }
}
