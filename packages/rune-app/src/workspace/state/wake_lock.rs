use super::{Entry, State, Tab};
use crate::platform;

fn entry_is_local(
    s: &State,
    entry: Option<&Entry>,
    agent: Option<&crate::agent::Ui>,
    active: bool,
) -> bool {
    if let Some(binding) = entry.and_then(|e| e.binding.as_ref()) {
        return platform::wake_lock::is_local_backend(binding);
    }
    if let Some(local) = agent.and_then(crate::agent::Ui::is_local_backend) {
        return local;
    }
    if entry.is_some_and(|e| {
        e.selected_server.is_some()
            || matches!(
                &e.saved,
                Tab::Workspace(w) if w.backend_id.as_deref().is_some_and(|id| id != "external" && id != "web")
            )
    }) {
        return false;
    }
    if active && let Some(l) = s.screen.launcher() {
        return l.connection.as_ref().map_or_else(
            || l.local_connection(),
            platform::wake_lock::is_local_backend,
        );
    }
    crate::is_local_window(s)
}

pub(crate) fn has_wake_lock_eligible_work(s: &State) -> bool {
    let active_entry = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.get(ui.active));
    if !s.screen.is_launcher()
        && entry_is_local(s, active_entry, s.agent.as_ref(), true)
        && super::super::cache::has_wake_lock_eligible_work(&s.phase, s.agent.as_ref())
    {
        return true;
    }
    s.workspace.as_ref().is_some_and(|ui| {
        ui.entries.iter().any(|entry| {
            entry.cache.as_ref().is_some_and(|cache| {
                entry_is_local(s, Some(entry), cache.agent(), false)
                    && cache.has_wake_lock_eligible_work()
            })
        })
    })
}
