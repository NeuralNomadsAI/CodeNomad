use crate::transport::WorkspaceEvent;
use std::collections::VecDeque;

const MAX_WORKSPACE_EVENTS: usize = 256;
const MAX_WORKSPACE_EVENT_BYTES: usize = 512 * 1024;

#[derive(Default)]
pub(super) struct WorkspaceEventQueue {
    events: VecDeque<(WorkspaceEvent, usize)>,
    pub(super) bytes: usize,
}

impl WorkspaceEventQueue {
    pub(super) fn clear(&mut self) {
        self.events.clear();
        self.bytes = 0;
    }

    pub(super) fn push(&mut self, event: WorkspaceEvent) -> bool {
        let size = workspace_event_bytes(&event);
        if size > MAX_WORKSPACE_EVENT_BYTES {
            return true;
        }
        let mut overflow = false;
        while self.events.len() >= MAX_WORKSPACE_EVENTS
            || self.bytes.saturating_add(size) > MAX_WORKSPACE_EVENT_BYTES
        {
            let Some((_, dropped)) = self.events.pop_front() else {
                break;
            };
            self.bytes = self.bytes.saturating_sub(dropped);
            overflow = true;
        }
        self.bytes = self.bytes.saturating_add(size);
        self.events.push_back((event, size));
        overflow
    }

    pub(super) fn drain(&mut self) -> impl Iterator<Item = WorkspaceEvent> + '_ {
        self.bytes = 0;
        self.events.drain(..).map(|(event, _)| event)
    }
}

fn workspace_event_bytes(event: &WorkspaceEvent) -> usize {
    match event {
        WorkspaceEvent::FilesChanged {
            workspace_id,
            changes,
        } => changes.iter().fold(workspace_id.len() + 64, |acc, change| {
            acc.saturating_add(change.directory.len())
                .saturating_add(change.path.len())
                .saturating_add(64)
        }),
        WorkspaceEvent::NativeFilesystemChanged { workspace_id }
        | WorkspaceEvent::WorktreesChanged { workspace_id }
        | WorkspaceEvent::ShellExited { workspace_id }
        | WorkspaceEvent::Stopped { workspace_id, .. } => workspace_id.len() + 64,
        WorkspaceEvent::SessionJobsChanged {
            workspace_id,
            session_id,
        } => workspace_id
            .len()
            .saturating_add(session_id.len())
            .saturating_add(64),
        WorkspaceEvent::IntegrationsChanged {
            workspace_id,
            directory,
            ..
        } => workspace_id.len() + directory.as_ref().map_or(0, String::len) + 64,
        WorkspaceEvent::TemporaryChanged { folders } => folders
            .iter()
            .fold(64usize, |acc, folder| acc.saturating_add(folder.len() + 32)),
        WorkspaceEvent::SessionGoalChanged {
            workspace_id,
            session_id,
            snapshot,
        } => {
            let goal_bytes = match snapshot {
                crate::session_goal::Snapshot::Goal(Some(goal)) => {
                    goal.id.len()
                        + goal.objective.len()
                        + goal.reason.as_ref().map_or(0, String::len)
                }
                _ => 0,
            };
            workspace_id
                .len()
                .saturating_add(session_id.len())
                .saturating_add(goal_bytes)
                .saturating_add(64)
        }
        _ => 64,
    }
}
