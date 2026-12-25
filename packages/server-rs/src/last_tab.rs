//! The tab, known by its workspace, each conversation was last written to from: the agent's preview and
//! interface follow it.
use std::{collections::VecDeque, sync::Mutex};

/// As many conversations as inspections are kept for.
const SESSIONS: usize = 128;

/// Each conversation with its tab, the oldest message first and forgotten first.
#[derive(Default)]
pub(crate) struct LastTabs(Mutex<VecDeque<(String, String)>>);

impl LastTabs {
    pub(crate) fn get(&self, session: &str) -> Option<String> {
        let kept = self.0.lock().unwrap_or_else(|e| e.into_inner());
        kept.iter().find(|(id, _)| id == session).map(|(_, workspace)| workspace.clone())
    }

    /// Keeps a conversation's tab, and tells whether it is another one than before.
    fn set(&self, session: &str, workspace: &str) -> bool {
        let mut kept = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let previous = kept.iter().position(|(id, _)| id == session).and_then(|at| kept.remove(at));
        kept.push_back((session.to_owned(), workspace.to_owned()));
        if kept.len() > SESSIONS {
            kept.pop_front();
        }
        previous.is_none_or(|(_, previous)| previous != workspace)
    }
}

/// The user wrote to `session` from the tab of `workspace`.
pub(crate) fn note(app: &crate::App, session: &str, workspace: &str) {
    if app.native_browser.last_tabs.set(session, workspace) {
        app.automation_selections.follow(session);
    }
}
