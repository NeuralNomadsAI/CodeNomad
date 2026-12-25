//! Host-decided single web preview owner per session (mirrors Tauri `browser_preview_owners.rs`).
use codenomad_client::runtime::SystemTime;
use std::collections::{HashMap, VecDeque};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreviewOwner {
    pub(crate) window: String,
    pub(crate) instance_id: String,
    pub(crate) revision: u64,
    /// The latest opened of two computers' previews keeps the conversation.
    pub(crate) opened: SystemTime,
}

#[derive(Default)]
pub(crate) struct BrowserPreviewOwners {
    owners: HashMap<String, PreviewOwner>,
    recent: VecDeque<(String, String, String)>,
    revision: u64,
}

impl BrowserPreviewOwners {
    pub(crate) fn get(&self, session_id: &str) -> Option<&PreviewOwner> {
        self.owners.get(session_id)
    }

    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    pub(super) fn sessions_in<'a>(&'a self, tab: &'a str) -> impl Iterator<Item = &'a str> {
        self.owners.iter().filter_map(move |(session, owner)| {
            (owner.window == super::MAIN_WINDOW_ID && owner.instance_id == tab)
                .then_some(session.as_str())
        })
    }

    pub(crate) fn used(&mut self, session_id: String, window: &str, instance_id: String) {
        self.recent.retain(|(session, owner, id)| {
            session != &session_id || owner != window || id != &instance_id
        });
        self.recent
            .push_front((session_id, window.into(), instance_id));
        while self.recent.len() > 512 {
            self.recent.pop_back();
        }
    }

    /// Claim or transfer ownership for `session_id`.
    ///
    /// A session has at most one preview owner across all tabs. Transferring from another tab
    /// in the same window requires passing that owner's exact `transfer_revision`.
    pub(crate) fn request(
        &mut self,
        session_id: &str,
        window: &str,
        instance_id: &str,
        transfer_revision: Option<u64>,
    ) -> (PreviewOwner, Option<PreviewOwner>) {
        if let Some(owner) = self.owners.get(session_id)
            && (owner.window != window
                || owner.instance_id == instance_id
                || Some(owner.revision) != transfer_revision)
        {
            return (owner.clone(), None);
        }
        self.revision += 1;
        let owner = PreviewOwner {
            window: window.into(),
            instance_id: instance_id.into(),
            revision: self.revision,
            opened: SystemTime::now(),
        };
        let previous = self.owners.insert(session_id.into(), owner.clone());
        (owner, previous)
    }

    pub(crate) fn release(
        &mut self,
        window: &str,
        instance_id: Option<&str>,
    ) -> Vec<(String, PreviewOwner, u64)> {
        self.recent.retain(|(_, owner, id)| {
            owner != window || instance_id.is_some_and(|instance| id != instance)
        });
        let revision = &mut self.revision;
        let mut released = Vec::new();
        self.owners.retain(|session_id, owner| {
            if owner.window != window || instance_id.is_some_and(|id| owner.instance_id != id) {
                return true;
            }
            *revision += 1;
            released.push((session_id.clone(), owner.clone(), *revision));
            false
        });
        released
    }

    pub(crate) fn release_session_owner(
        &mut self,
        session_id: &str,
        window: &str,
        instance_id: &str,
    ) -> bool {
        let matches = self
            .owners
            .get(session_id)
            .is_some_and(|owner| owner.window == window && owner.instance_id == instance_id);
        if matches {
            self.owners.remove(session_id);
            self.revision += 1;
            true
        } else {
            false
        }
    }

    pub(crate) fn release_session(&mut self, session_id: &str) -> Option<PreviewOwner> {
        self.recent.retain(|(session, _, _)| session != session_id);
        let removed = self.owners.remove(session_id);
        if removed.is_some() {
            self.revision += 1;
        }
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_owner_per_session_and_exact_revision_transfer() {
        let mut owners = BrowserPreviewOwners::default();
        let (first, prev) = owners.request("ses-1", "main", "tab-a", None);
        assert!(prev.is_none());
        assert_eq!(first.instance_id, "tab-a");

        // Second tab cannot steal without matching transfer revision.
        let (denied, prev) = owners.request("ses-1", "main", "tab-b", None);
        assert_eq!(denied, first);
        assert!(prev.is_none());

        // Different window cannot transfer even with revision.
        let (other_win, _) = owners.request("ses-1", "other", "tab-b", Some(first.revision));
        assert_eq!(other_win, first);

        // Same window + exact revision transfers cleanly.
        let (transferred, previous) =
            owners.request("ses-1", "main", "tab-b", Some(first.revision));
        assert_eq!(previous, Some(first.clone()));
        assert_eq!(transferred.instance_id, "tab-b");
        assert!(transferred.revision > first.revision);

        // Closing old tab does not release new owner; closing new tab does.
        assert!(owners.release("main", Some("tab-a")).is_empty());
        let released = owners.release("main", Some("tab-b"));
        assert_eq!(released.len(), 1);
        assert_eq!(released[0].0, "ses-1");
        assert!(owners.get("ses-1").is_none());
    }
}
