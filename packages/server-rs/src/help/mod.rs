//! `tools.codenomad.help`: CodeNomad's notes, read on demand. The instruction entries written into a conversation
//! only point here.
use serde_json::Value;

const DEFINITION: &str = include_str!("tool.json");
const INVALID: &str = "Unknown help topic. Use topic: browser or worktrees.";

const WORKTREES: &str = concat!(
    "This session is being used through CodeNomad. The opened local repository and its Git worktrees form the CodeNomad project. A session's native location is its execution directory; moving between that repository's worktrees keeps it in the same project.\n\n",
    "Creating a worktree and moving a conversation are separate actions. Creating a branch or worktree alone does not move this session. A request to continue this conversation's task in a worktree authorizes changing its native location, unless the user explicitly asks to preserve the current location.\n\n",
    "When working elsewhere, use absolute paths and the tools' working-directory parameter (for example, shell workdir). Read and follow the instructions applicable to the files you edit there.\n\n",
    "Use session_move for an authorized change of the conversation's working context. A one-off command or test in another directory only needs workdir. Never move merely to repair UI classification. Do not independently relocate a child session; moving a session cascades to its same-location children, while CodeNomad's UI handles complete family moves including split-location members.\n\n",
    "An explicit change of attachment becomes the new choice to preserve. Use the destination's exact directory spelling; do not infer a new attachment from the last directory used by a tool.\n\n",
    "Unless the user specifies another destination, create worktrees under the local main checkout's .codenomad/worktrees directory, not recursively beneath the current linked checkout. Use a named branch starting at the current session checkout's HEAD unless another revision or a detached checkout is requested. Uncommitted changes remain in the original worktree. Preserve Git's refusal to reuse a branch checked out elsewhere; never force or reset it to make creation succeed.\n\n",
    "Prefer native worktree operations when available. Native creation can produce a detached checkout: select or create the requested branch with Git without resetting an existing branch. If using Git directly, create an ordinary registered linked worktree, keep .codenomad/worktrees excluded from tracking using Git's resolved info/exclude path, and report its exact directory and branch. CodeNomad discovers registered worktrees regardless of who created them.",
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
