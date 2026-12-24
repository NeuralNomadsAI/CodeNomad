//! A fork or a session deletion already sent: OpenCode copies or removes every message before it
//! answers, and dropping the request can cancel that work.
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::Duration,
};

/// How long OpenCode may take to answer one.
pub(crate) const LONG_WRITE: Duration = Duration::from_secs(30 * 60);

/// Whether this OpenCode request forks or deletes a conversation.
pub(crate) fn is_long_write(method: &str, route: &str) -> bool {
    let Some(tail) = route.strip_prefix("/api/session/") else { return false };
    match tail.split_once('/') {
        Some((session, action)) => !session.is_empty() && action == "fork" && method == "POST",
        None => !tail.is_empty() && method == "DELETE",
    }
}

#[cfg(test)]
#[test]
fn only_forking_and_deleting_a_conversation_are_long_writes() {
    assert!(is_long_write("POST", "/api/session/ses_a/fork"));
    assert!(is_long_write("DELETE", "/api/session/ses_a"));
    for (method, route) in [
        ("GET", "/api/session/ses_a"),
        ("POST", "/api/session/ses_a/prompt"),
        ("DELETE", "/api/session/ses_a/instructions/entries/memory"),
        ("DELETE", "/api/session/"),
        ("POST", "/api/session"),
    ] {
        assert!(!is_long_write(method, route), "{method} {route}");
    }
}

/// Conversations being forked, by workspace and source.
static FORKING: LazyLock<Mutex<HashMap<(String, String), usize>>> = LazyLock::new(Mutex::default);

/// Whether a fork of `session` sent through `workspace` is still waiting for OpenCode.
pub(crate) fn forking(workspace: &str, session: &str) -> bool {
    FORKING.lock().unwrap().contains_key(&(workspace.to_owned(), session.to_owned()))
}

/// Held until OpenCode answers.
pub(crate) struct LongWrite(Option<(String, String)>);

impl LongWrite {
    pub(crate) fn fork(workspace: &str, session: &str) -> Self {
        let key = (workspace.to_owned(), session.to_owned());
        *FORKING.lock().unwrap().entry(key.clone()).or_default() += 1;
        Self(Some(key))
    }

    pub(crate) fn deletion() -> Self {
        Self(None)
    }
}

impl Drop for LongWrite {
    fn drop(&mut self) {
        let Some(key) = &self.0 else { return };
        let mut forking = FORKING.lock().unwrap();
        match forking.get_mut(key) {
            Some(count) if *count > 1 => *count -= 1,
            _ => _ = forking.remove(key),
        }
    }
}
